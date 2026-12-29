use super::{Index, Mappings, disk::Store};
use crate::{
    graph::id,
    source::{Result, Workspace},
};
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use tokio::sync::{Mutex, watch};

#[derive(Default, Clone, PartialEq, Eq)]
pub struct Plan {
    pub rebuild: bool,
    pub files: Option<Vec<String>>,
    pub mappings: Option<Mappings>,
    pub check_only: bool,
}

#[derive(Clone, serde::Serialize)]
pub struct Job {
    pub job_id: String,
    pub stage: &'static str,
    pub base_revision: Option<String>,
    pub reason: Option<&'static str>,
    pub recalculated: usize,
}

#[derive(Clone)]
pub struct Publication {
    pub index: Arc<Index>,
    pub job: Job,
}

type Updates = watch::Receiver<Option<Result<Publication>>>;
struct Active {
    plan: Plan,
    updates: Updates,
    job: Job,
}

#[derive(Default)]
struct State {
    sequence: u64,
    index: Option<Arc<Index>>,
    recovery: Option<&'static str>,
    stale: bool,
    active: Option<Active>,
    last: Option<Job>,
}

pub struct Status {
    pub index: Option<Arc<Index>>,
    pub state: &'static str,
    pub recovery: Option<&'static str>,
    pub job: Option<Job>,
    pub running: bool,
}

pub struct Coordinator {
    root: Arc<Workspace>,
    store: Store,
    pub manual: bool,
    pub stopping: AtomicBool,
    state: Mutex<State>,
    slots: tokio::sync::Semaphore,
}

impl Coordinator {
    pub fn open(root: Arc<Workspace>, base: &Path, manual: bool) -> Result<Arc<Self>> {
        let store = Store::open(&root, base)?;
        let mut state = State::default();
        match store.load() {
            Ok(index) => state.index = index.map(Arc::new),
            Err(code @ ("INVALID_INDEX" | "SCHEMA_MISMATCH" | "INVALID_GRAPH")) => {
                state.recovery = Some(code)
            }
            Err(code) => return Err(code),
        }
        Ok(Arc::new(Self {
            root,
            store,
            manual,
            stopping: AtomicBool::new(false),
            state: Mutex::new(state),
            slots: tokio::sync::Semaphore::new(32),
        }))
    }

    pub async fn status(&self, job_id: Option<&str>) -> Status {
        let s = self.state.lock().await;
        let job = s
            .active
            .as_ref()
            .map(|a| &a.job)
            .into_iter()
            .chain(s.last.as_ref())
            .find(|j| job_id.is_none_or(|v| j.job_id == v))
            .cloned();
        let state = match &s.index {
            None if s.recovery.is_some()
                || s.last.as_ref().is_some_and(|j| j.stage == "failed") =>
            {
                "failed"
            }
            None => "unindexed",
            Some(_) if s.stale => "stale",
            Some(i) if i.coverage.failed > 0 || i.coverage.skipped > 0 => "partial",
            Some(_) => "ready",
        };
        Status {
            index: s.index.clone(),
            state,
            recovery: s.recovery,
            job,
            running: s.active.is_some(),
        }
    }

    // The supervisor owns the writer slot through commit, even if a request is dropped.
    pub async fn run(
        self: &Arc<Self>,
        request: Option<Plan>,
        cancelled: impl Fn() -> bool + Send + Sync + 'static,
    ) -> Result<Publication> {
        if cancelled() || self.stopping.load(Ordering::Acquire) {
            return Err("CANCELLED");
        }
        let _permit = self.slots.try_acquire().map_err(|_| "INDEX_BUSY")?;
        let mut state = self.state.lock().await;
        let automatic = request.is_none();
        if let Some(reason) = state.recovery
            && !request.as_ref().is_some_and(|r| r.rebuild)
        {
            return Err(reason);
        }
        let old = state.index.clone();
        let mut plan = match request {
            Some(request) => request,
            None => {
                let index = old.as_ref().ok_or("NOT_INDEXED")?;
                Plan {
                    files: index.scope.clone(),
                    check_only: self.manual,
                    ..Plan::default()
                }
            }
        };
        if let Some(files) = &mut plan.files {
            files.sort();
            files.dedup();
        }
        if plan.mappings.is_none() {
            plan.mappings = Some(old.as_ref().map(|i| i.mappings.clone()).unwrap_or_default());
        }
        let mut updates = if let Some(active) = &state.active {
            if active.plan != plan {
                return Err("INDEX_BUSY");
            }
            active.updates.clone()
        } else {
            state.sequence += 1;
            let base_revision = old.as_ref().map(|i| i.revision.clone());
            let mut job = Job {
                job_id: id(&[
                    &self.root.id,
                    base_revision.as_deref().unwrap_or(""),
                    &state.sequence.to_string(),
                ]),
                base_revision,
                stage: "running",
                reason: None,
                recalculated: 0,
            };
            let (tx, rx) = watch::channel(None);
            state.active = Some(Active {
                plan: plan.clone(),
                updates: rx.clone(),
                job: job.clone(),
            });
            let owner = self.clone();
            tokio::spawn(async move {
                let worker = owner.clone();
                let result = tokio::task::spawn_blocking(move || {
                    let stop = || cancelled() || worker.stopping.load(Ordering::Acquire);
                    let previous = if plan.rebuild { None } else { old.as_deref() };
                    let mappings = plan.mappings.unwrap_or_default();
                    let Some(index) = Index::stage(
                        &worker.root,
                        previous,
                        plan.files,
                        &mappings,
                        plan.check_only,
                        stop,
                    )?
                    else {
                        return old.ok_or("INVALID_INDEX");
                    };
                    worker.store.publish(&worker.root, &index, stop)?;
                    Ok(Arc::new(index))
                })
                .await
                .unwrap_or(Err("INDEX_IO"));
                let mut s = owner.state.lock().await;
                s.active = None;
                match &result {
                    Ok(index) => {
                        job.stage = "succeeded";
                        if job.base_revision.as_ref() != Some(&index.revision) {
                            job.recalculated = index.recalculated.len();
                        }
                        s.stale = false;
                        s.recovery = None;
                        s.index = Some(index.clone());
                    }
                    Err(code) => {
                        job.reason = Some(code);
                        job.stage = if *code == "CANCELLED" {
                            "cancelled"
                        } else {
                            "failed"
                        };
                        if automatic || *code == "STALE_SOURCE" {
                            s.stale = true;
                        }
                    }
                }
                if !automatic || result.is_err() || job.recalculated != 0 {
                    s.last = Some(job.clone());
                }
                tx.send_replace(Some(result.map(|index| Publication { index, job })));
            });
            rx
        };
        drop(state);
        updates.changed().await.map_err(|_| "CANCELLED")?;
        updates.borrow_and_update().clone().ok_or("CANCELLED")?
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[tokio::test]
    async fn shared_job_isolated_snapshots_and_cancellation() {
        let temp = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let path = temp.path().join("lib.js");
        std::fs::write(&path, "function before(){}").unwrap();
        let root = Arc::new(Workspace::open(temp.path()).unwrap());
        let coord = Coordinator::open(root, data.path(), false).unwrap();
        let slots = coord.slots.try_acquire_many(32).unwrap();
        assert_eq!(
            coord.run(Some(Plan::default()), || false).await.err(),
            Some("INDEX_BUSY")
        );
        drop(slots);
        let before = coord.run(Some(Plan::default()), || false).await.unwrap();
        std::fs::write(&path, "function after(){}").unwrap();
        let gate = Arc::new(AtomicUsize::new(0));
        let hold = gate.clone();
        let first = coord.clone();
        let first = tokio::spawn(async move {
            first
                .run(None, move || {
                    let n = hold.fetch_add(1, Ordering::SeqCst);
                    if n == 1 {
                        let start = std::time::Instant::now();
                        while hold.load(Ordering::SeqCst) < 3 && start.elapsed().as_secs() < 5 {
                            std::thread::yield_now();
                        }
                    }
                    false
                })
                .await
                .unwrap()
        });
        while gate.load(Ordering::SeqCst) < 2 {
            tokio::task::yield_now().await;
        }
        let s = coord.status(None).await;
        assert!(s.running);
        assert_eq!(s.index.unwrap().revision, before.index.revision);
        assert_eq!(
            coord
                .run(
                    Some(Plan {
                        rebuild: true,
                        ..Plan::default()
                    }),
                    || false
                )
                .await
                .err(),
            Some("INDEX_BUSY")
        );
        let second = coord.clone();
        let second = tokio::spawn(async move { second.run(None, || false).await.unwrap() });
        tokio::task::yield_now().await;
        gate.store(3, Ordering::SeqCst);
        let a = first.await.unwrap();
        let b = second.await.unwrap();
        assert_eq!(a.job.job_id, b.job.job_id);
        assert!(Arc::ptr_eq(&a.index, &b.index));
        assert_ne!(a.index.revision, before.index.revision);
        assert!(
            before
                .index
                .graph
                .nodes
                .values()
                .any(|n| n.label == "before")
        );
        assert!(!a.index.graph.nodes.values().any(|n| n.label == "before"));
        std::fs::write(&path, "function third(){}").unwrap();
        let polls = AtomicUsize::new(0);
        assert_eq!(
            coord
                .run(None, move || polls.fetch_add(1, Ordering::SeqCst) > 2)
                .await
                .err(),
            Some("CANCELLED")
        );
        let s = coord.status(None).await;
        assert_eq!(s.job.unwrap().stage, "cancelled");
        assert_eq!(s.index.unwrap().revision, a.index.revision);
    }
}
