use super::*;
use crate::storage::{
    Mappings,
    coordinator::{Coordinator, Plan},
};
use redb::{BackendError, StorageBackend, backends::FileBackend};
use std::{
    ops::Bound,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

#[derive(Debug)]
struct DiskLimit {
    file: FileBackend,
    full: Arc<AtomicBool>,
}
type Io<T> = std::result::Result<T, BackendError>;
impl StorageBackend for DiskLimit {
    fn len(&self) -> Io<u64> {
        self.file.len()
    }
    fn set_len(&self, len: u64) -> Io<()> {
        self.file.set_len(len)
    }
    fn read(&self, offset: u64, data: &mut [u8]) -> Io<()> {
        self.file.read(offset, data)
    }
    fn write(&self, offset: u64, data: &[u8]) -> Io<()> {
        if self.full.load(Ordering::SeqCst) {
            return Err(std::io::Error::from(std::io::ErrorKind::StorageFull).into());
        }
        self.file.write(offset, data)
    }
    fn sync_data(&self) -> Io<()> {
        self.file.sync_data()
    }
    fn close(&self) -> Io<()> {
        self.file.close()
    }
    fn try_lock_range(&self, a: Bound<u64>, b: Bound<u64>) -> Io<bool> {
        self.file.try_lock_range(a, b)
    }
    fn unlock_range(&self, a: Bound<u64>, b: Bound<u64>) -> Io<()> {
        self.file.unlock_range(a, b)
    }
}

#[test]
fn disk_full_keeps_previous_transaction() {
    let dir = tempfile::tempdir().unwrap();
    let base = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.js");
    fs::write(&path, "function a(){}").unwrap();
    let root = Workspace::open(dir.path()).unwrap();
    let cache = base.path().join("cache.redb");
    let file = fs::File::create_new(&cache).unwrap();
    let full = Arc::new(AtomicBool::new(false));
    let backend = DiskLimit {
        file: FileBackend::new(file),
        full: full.clone(),
    };
    let database = Database::builder().create_with_backend(backend).unwrap();
    let store = Store {
        database,
        workspace: root.id.clone(),
    };
    let idx = Index::build(&root, None, &Mappings::new(), || false).unwrap();
    store.publish(&root, &idx, || false).unwrap();
    fs::write(&path, "function b(){}").unwrap();
    let other = Index::build(&root, None, &Mappings::new(), || false).unwrap();
    full.store(true, Ordering::SeqCst);
    assert_eq!(store.publish(&root, &other, || false), Err(FAILED));
    drop(store);
    let store = Store {
        database: Database::open(&cache).unwrap(),
        workspace: root.id.clone(),
    };
    assert_eq!(store.load().unwrap().unwrap().revision, idx.revision);
}

#[tokio::test]
async fn incompatible_manifest_requires_explicit_rebuild() {
    let dir = tempfile::tempdir().unwrap();
    let base = tempfile::tempdir().unwrap();
    let root = Arc::new(Workspace::open(dir.path()).unwrap());
    let store = Store::open(&root, base.path()).unwrap();
    let idx = Index::build(&root, None, &Mappings::new(), || false).unwrap();
    store.publish(&root, &idx, || false).unwrap();
    let mut old: Manifest = rows(&store.database.begin_read().unwrap(), META)
        .unwrap()
        .remove("published")
        .unwrap();
    old.schema = 0;
    let tx = store.database.begin_write().unwrap();
    replace(&tx, META, [("published", old)], &|| false).unwrap();
    tx.commit().unwrap();
    drop(store);
    let coord = Coordinator::open(root.clone(), base.path(), false).unwrap();
    assert_eq!(coord.status(None).await.recovery, Some("SCHEMA_MISMATCH"));
    assert_eq!(
        coord.run(Some(Plan::default()), || false).await.err(),
        Some("SCHEMA_MISMATCH")
    );
    let plan = Plan {
        rebuild: true,
        ..Plan::default()
    };
    assert_eq!(
        coord.run(Some(plan.clone()), || true).await.err(),
        Some("CANCELLED")
    );
    assert_eq!(coord.status(None).await.recovery, Some("SCHEMA_MISMATCH"));
    let publication = coord.run(Some(plan), || false).await.unwrap();
    assert_ne!(publication.index.revision, idx.revision);
    assert!(coord.status(None).await.recovery.is_none());
}

#[test]
fn process_exit_during_transaction() {
    if let (Some(path), Some(base)) = (
        std::env::var_os("VEYLITH_CRASH_TEST_SOURCE"),
        std::env::var_os("VEYLITH_CRASH_TEST_DATA"),
    ) {
        let root = Workspace::open(Path::new(&path)).unwrap();
        let disk = Store::open(&root, Path::new(&base)).unwrap();
        let new = Index::build(&root, None, &Mappings::new(), || false).unwrap();
        let calls = std::cell::Cell::new(0);
        let _ = disk.publish(&root, &new, || {
            calls.set(calls.get() + 1);
            if calls.get() == 5 {
                std::process::exit(91)
            }
            false
        });
        panic!("Did not reach staged writes");
    }
    let dir = tempfile::tempdir().unwrap();
    let base = tempfile::tempdir().unwrap();
    let root = Workspace::open(dir.path()).unwrap();
    let script = dir.path().join("app.js");
    fs::write(&script, "function original(){}").unwrap();
    let disk = Store::open(&root, base.path()).unwrap();
    let old = Index::build(&root, None, &Mappings::new(), || false).unwrap();
    disk.publish(&root, &old, || false).unwrap();
    drop(disk);
    fs::write(&script, "function replacement(){}").unwrap();
    let result = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "storage::disk::tests::process_exit_during_transaction",
        ])
        .env("VEYLITH_CRASH_TEST_SOURCE", dir.path())
        .env("VEYLITH_CRASH_TEST_DATA", base.path())
        .output()
        .unwrap();
    assert_eq!(result.status.code(), Some(91));
    let reopened = Store::open(&root, base.path())
        .unwrap()
        .load()
        .unwrap()
        .unwrap();
    assert_eq!(reopened.revision, old.revision);
    assert_eq!(reopened.hashes, old.hashes);
    assert!(reopened.graph.nodes.values().any(|n| n.label == "original"));
}
