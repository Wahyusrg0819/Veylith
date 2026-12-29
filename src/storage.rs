use crate::{
    analysis,
    graph::{Graph, id},
    source::{self, DENIED, FILE_LIMIT, Result, TOTAL_LIMIT, Workspace},
};
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    time::{SystemTime, UNIX_EPOCH},
};

mod build;
pub mod coordinator;
pub mod disk;
mod html;
#[cfg(test)]
mod tests;

pub type Mappings = BTreeMap<(String, String), String>;

#[derive(Clone, Default, Serialize, serde::Deserialize)]
pub struct Coverage {
    pub processed: usize,
    pub failed: usize,
    pub skipped: usize,
    pub issues: Vec<(String, String)>,
}

impl Coverage {
    fn issue(&mut self, file: &str, reason: &'static str) {
        if self.issues.len() < 8 {
            self.issues
                .push((file.chars().take(160).collect(), reason.to_owned()));
        }
    }
}

#[derive(Clone, Default, Serialize, serde::Deserialize)]
struct FileReport {
    bytes: u64,
    error: Option<String>,
    coverage: Coverage,
    edges: std::ops::Range<usize>,
    diagnostics: std::ops::Range<usize>,
}

#[derive(Clone, Default)]
pub struct Index {
    pub graph: Graph,
    pub hashes: BTreeMap<String, String>,
    pub coverage: Coverage,
    pub revision: String,
    pub units: BTreeMap<String, (String, analysis::Unit)>,
    pub scope: Option<Vec<String>>,
    pub mappings: Mappings,
    reports: BTreeMap<String, FileReport>,
    dependents: BTreeMap<String, BTreeSet<String>>,
    pub recalculated: Vec<String>,
}

impl Index {
    #[cfg(test)]
    pub fn build(
        root: &Workspace,
        files: Option<Vec<String>>,
        mappings: &Mappings,
        cancelled: impl Fn() -> bool,
    ) -> Result<Self> {
        Self::stage(root, None, files, mappings, false, cancelled)?.ok_or("INVALID_INDEX")
    }

    // A missing file in a restricted scope stays authorized for a later repair.
    // Full scans also detect deletions and renames by comparing the two file lists.
    pub fn stage(
        root: &Workspace,
        previous: Option<&Index>,
        files: Option<Vec<String>>,
        mappings: &Mappings,
        check_only: bool,
        cancelled: impl Fn() -> bool,
    ) -> Result<Option<Self>> {
        let full = files.is_none();
        let selected: BTreeSet<String> = match files {
            Some(list)
                if list.is_empty()
                    || list
                        .iter()
                        .any(|p| !source::allowed(p) && !source::build_report(p)) =>
            {
                return Err(DENIED);
            }
            Some(list) => list.into_iter().collect(),
            None => root
                .paths(&cancelled)?
                .into_iter()
                .chain(
                    previous
                        .into_iter()
                        .flat_map(|index| index.reports.keys())
                        .filter(|p| source::build_report(p))
                        .cloned(),
                )
                .collect(),
        };
        let mut paths = selected.clone();
        if !full && let Some(old) = previous {
            paths.extend(old.reports.keys().cloned());
        }
        if paths.len() > 50_000 {
            return Err("LIMIT_EXCEEDED");
        }
        let scope = if full || previous.is_some_and(|i| i.scope.is_none()) {
            None
        } else {
            Some(paths.iter().cloned().collect())
        };
        for ((page, src), target) in mappings {
            if !source::allowed(page)
                || !page.ends_with(".html")
                || src.is_empty()
                || !source::allowed(target)
                || !target.ends_with(".js")
                || (!full && (!paths.contains(page) || !paths.contains(target)))
            {
                return Err(DENIED);
            }
        }
        let mut index = Self {
            scope,
            mappings: mappings.clone(),
            ..Self::default()
        };
        let mut dirty = BTreeSet::new();
        let mut remaining = TOTAL_LIMIT;
        if let Some(old) = previous {
            for (path, report) in &old.reports {
                if !paths.contains(path) {
                    dirty.insert(path.clone());
                } else if !selected.contains(path) {
                    remaining = remaining
                        .checked_sub(report.bytes)
                        .ok_or("LIMIT_EXCEEDED")?;
                    if let Some(hash) = old.hashes.get(path) {
                        index.hashes.insert(path.clone(), hash.clone());
                    }
                }
            }
            if &old.mappings != mappings {
                for key in old.mappings.keys().chain(mappings.keys()) {
                    if old.mappings.get(key) != mappings.get(key) {
                        dirty.insert(key.0.clone());
                    }
                }
            }
        }

        for file in &selected {
            if cancelled() {
                return Err("CANCELLED");
            }
            let mut report = FileReport::default();
            match root.read_checked(file, remaining, &cancelled) {
                Ok(snap) => {
                    report.bytes = snap.text.len() as u64;
                    remaining -= report.bytes;
                    index.hashes.insert(file.clone(), snap.hash);
                }
                Err(code @ (DENIED | "CANCELLED")) => return Err(code),
                Err(code) => {
                    report.error = Some(code.into());
                    report.coverage.failed = 1;
                    report.coverage.issue(file, code);
                }
            }
            if previous.is_none_or(|old| {
                old.hashes.get(file) != index.hashes.get(file)
                    || old
                        .reports
                        .get(file)
                        .is_none_or(|prior| prior.error != report.error)
            }) {
                dirty.insert(file.clone());
            }
            index.reports.insert(file.clone(), report);
        }
        let mut reused_nodes = BTreeMap::<&str, Vec<_>>::new();
        if let Some(old) = previous {
            if dirty.is_empty() && old.scope == index.scope && old.mappings == index.mappings {
                return Ok(None);
            }
            if check_only {
                return Err("STALE_SOURCE");
            }
            for (target, pages) in &old.dependents {
                if dirty.contains(target) {
                    dirty.extend(pages.iter().cloned());
                }
            }
            for (target, pages) in &old.dependents {
                for page in pages {
                    if !dirty.contains(page) {
                        index
                            .dependents
                            .entry(target.clone())
                            .or_default()
                            .insert(page.clone());
                    }
                }
            }
            for n in old.graph.nodes.values() {
                let owner = n
                    .page_id
                    .as_ref()
                    .and_then(|id| old.graph.nodes.get(id))
                    .unwrap_or(n);
                if !dirty.contains(&owner.file) {
                    reused_nodes.entry(&owner.file).or_default().push(n);
                }
            }
        }
        let mut units = BTreeMap::new();
        let mut paths: Vec<_> = paths.into_iter().collect();
        paths.sort_by_key(|path| path.ends_with(".html"));
        let mut total = Coverage::default();
        for file in paths {
            if cancelled() {
                return Err("CANCELLED");
            }
            let start = index.graph.edges.len();
            let diagnostic_start = index.graph.diagnostics.len();
            let mut report = if let Some(old) = previous.filter(|_| !dirty.contains(&file)) {
                let report = old.reports.get(&file).ok_or("INVALID_INDEX")?.clone();
                if let Some(unit) = old.units.get(&file) {
                    units.insert(file.clone(), unit.clone());
                }
                for n in reused_nodes.remove(file.as_str()).unwrap_or_default() {
                    index.graph.nodes.insert(n.node_id.clone(), n.clone());
                }
                for e in old
                    .graph
                    .edges
                    .get(report.edges.clone())
                    .ok_or("INVALID_INDEX")?
                {
                    index.graph.push_edge(e.clone());
                }
                index.graph.diagnostics.extend_from_slice(
                    old.graph
                        .diagnostics
                        .get(report.diagnostics.clone())
                        .ok_or("INVALID_INDEX")?,
                );
                report
            } else {
                let mut report = index
                    .reports
                    .remove(&file)
                    .or_else(|| previous?.reports.get(&file).cloned())
                    .ok_or("INVALID_INDEX")?;
                if report.error.is_none() {
                    let snap = index.verified_checked(root, &file, &cancelled)?;
                    let source = id(&[&file, &snap.hash]);
                    index.recalculated.push(file.clone());
                    if source::build_report(&file) {
                        match build::parse(&file, &source, &snap.text, &cancelled) {
                            Ok(graph) => {
                                if !graph.diagnostics.is_empty() {
                                    index.coverage.skipped = graph.diagnostics.len();
                                    index.coverage.issue(&file, "UNRESOLVED_CHUNK");
                                }
                                index.graph.nodes.extend(graph.nodes);
                                index.graph.diagnostics.extend(graph.diagnostics);
                                for edge in graph.edges {
                                    index.graph.push_edge(edge);
                                }
                            }
                            Err("CANCELLED") => return Err("CANCELLED"),
                            Err(code) => {
                                index.coverage.failed = 1;
                                index.coverage.issue(&file, code);
                            }
                        }
                    } else if file.ends_with(".js") {
                        match analysis::javascript_at(
                            &mut index.graph,
                            &source,
                            &file,
                            &snap.text,
                            0,
                            &cancelled,
                        ) {
                            Ok(unit) => {
                                if unit.incomplete {
                                    index.coverage.issue(&file, "UNRESOLVED_BINDING");
                                }
                                units.insert(file.clone(), (source, unit));
                            }
                            Err("CANCELLED") => return Err("CANCELLED"),
                            Err(code) => {
                                index.coverage.failed = 1;
                                index.coverage.issue(&file, code);
                            }
                        }
                    } else {
                        index.page(&file, &source, &snap.text, &units, mappings, &cancelled)?;
                    }
                    if cancelled() {
                        return Err("CANCELLED");
                    }
                    index.coverage.processed = usize::from(index.coverage.failed == 0);
                    report.coverage = std::mem::take(&mut index.coverage);
                }
                report
            };
            report.edges = start..index.graph.edges.len();
            report.diagnostics = diagnostic_start..index.graph.diagnostics.len();
            total.processed += report.coverage.processed;
            total.failed += report.coverage.failed;
            total.skipped += report.coverage.skipped;
            total.issues.extend(
                report
                    .coverage
                    .issues
                    .iter()
                    .take(8 - total.issues.len())
                    .cloned(),
            );
            index.reports.insert(file, report);
        }
        index.coverage = total;
        index.units = units;
        index.graph.validate()?;
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| "CLOCK_ERROR")?
            .as_nanos();
        index.revision = id(&[
            &root.id,
            &timestamp.to_string(),
            previous.map_or("", |i| &i.revision),
        ]);
        Ok(Some(index))
    }

    pub fn verified(&self, root: &Workspace, file: &str) -> Result<source::Snapshot> {
        self.verified_checked(root, file, || false)
    }

    fn verified_checked(
        &self,
        root: &Workspace,
        file: &str,
        cancelled: impl Fn() -> bool,
    ) -> Result<source::Snapshot> {
        let expected = self.hashes.get(file).ok_or("STALE_SOURCE")?;
        let snapshot = root
            .read_checked(file, FILE_LIMIT, cancelled)
            .map_err(|code| {
                if code == "CANCELLED" {
                    code
                } else {
                    "STALE_SOURCE"
                }
            })?;
        if &snapshot.hash != expected {
            return Err("STALE_SOURCE");
        }
        Ok(snapshot)
    }
}
