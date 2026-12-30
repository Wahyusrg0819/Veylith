use super::*;
use std::fs;

fn setup(files: &[(&str, &str)]) -> (tempfile::TempDir, Workspace, Index) {
    let dir = tempfile::tempdir().unwrap();
    let mut scope = vec![];
    for &(file, source) in files {
        fs::write(dir.path().join(file), source).unwrap();
        scope.push(file.into());
    }
    let root = Workspace::open(dir.path()).unwrap();
    let idx = Index::build(&root, Some(scope), &Mappings::new(), || false).unwrap();
    (dir, root, idx)
}

#[test]
fn planner_selects_graph_local_vectors_and_rg() {
    let (_d, root, idx) = setup(&[(
        "ui.js",
        "function saveProfile(){return 'sample phrase'} function cancelForm(){}",
    )]);
    for (query, kind, label) in [
        ("saveProfile", "function", "saveProfile"),
        ("simpan profil", "semantic", "saveProfile"),
        ("abort", "semantic", "cancelForm"),
        ("regex:sample\\s+phrase", "regex", ""),
        ("\"sample phrase\"", "literal", ""),
        ("chunks", "chunk", "ui.js"),
        ("ui.js", "file", "ui.js"),
    ] {
        let data = idx.search(&root, "auto", query, None, 10).unwrap();
        assert_eq!(data["plan"]["kind"], kind, "{query}");
        if !label.is_empty() {
            assert_eq!(data["matches"][0]["label"], label);
        } else {
            assert_eq!(data["matches"][0]["kind"], "source_match");
        }
    }
    assert_eq!(
        idx.search(&root, "auto", "regex:[", None, 1).unwrap_err(),
        "INVALID_REGEX"
    );
}

#[test]
fn fallback_cursor_stays_in_scope_and_in_order() {
    let (_d, root, idx) = setup(&[("ui.js", "function saveOne(){} function saveTwo(){}")]);
    let first = crate::context::Page::new(&root, &idx, "auto", "simpan", None, 1, None).unwrap();
    let second = crate::context::Page::new(
        &root,
        &idx,
        "auto",
        "simpan",
        None,
        1,
        Some(&first.cursor(1)),
    )
    .unwrap();
    let a = idx
        .search_page(&root, "auto", "simpan", None, &first)
        .unwrap();
    let b = idx
        .search_page(&root, "auto", "simpan", None, &second)
        .unwrap();
    assert_eq!(a["total"], 2);
    assert_eq!(b["total"], 2);
    assert_ne!(a["matches"][0]["node_id"], b["matches"][0]["node_id"]);
    assert!(
        idx.search(&root, "semantic", "save", Some("unknown"), 1)
            .is_err()
    );
}

#[test]
fn language_adapters_preserve_original_byte_ranges() {
    let files = [
        (
            "a.ts",
            "import type {T} from './types.ts'; export function saveA(x: T): T {return x}",
        ),
        (
            "b.tsx",
            "export function saveB(x: string) {return <button>{x}</button>}",
        ),
        ("c.jsx", "export function saveC() {return <button/>}"),
        (
            "d.vue",
            "<template>💾</template>\r\n<script setup lang='ts'>\r\nfunction saveD(n:number){return n}\r\n</script>",
        ),
        (
            "e.svelte",
            "<script>function saveE(){ return 1 }</script><h1>hello</h1>",
        ),
    ];
    let (_d, root, idx) = setup(&files);
    assert_eq!(idx.coverage.processed, 5, "{:?}", idx.coverage.issues);
    assert_eq!(idx.coverage.skipped, 0);
    for ((file, text), label) in files
        .iter()
        .zip(["saveA", "saveB", "saveC", "saveD", "saveE"])
    {
        let found = idx.search(&root, "function", label, None, 1).unwrap();
        let item = &found["matches"][0];
        assert_eq!(&item["file"], file);
        let start = item["locator"]["start"].as_u64().unwrap() as usize;
        assert!(text[start..].starts_with("function save"));
    }
    assert_eq!(
        idx.search(&root, "component", "*", None, 10).unwrap()["total"],
        2
    );
}

#[test]
fn failed_component_stays_searchable_without_fabricated_edges() {
    let (_d, root, idx) = setup(&[("Card.vue", "<script lang='coffee'>save = -> 1</script>")]);
    assert_eq!(idx.health()["failed"], 1);
    assert_eq!(
        idx.search(&root, "literal", "save", None, 1).unwrap()["total"],
        1
    );
    assert!(idx.graph.edges.is_empty());
}

#[test]
fn incremental_links_survive_restart_and_follow_reexports() {
    let (dir, root, idx) = setup(&[
        ("a.js", "import {save} from './b.js';save()"),
        ("b.js", "export {save} from './c.js'"),
        ("c.js", "export function save(){}"),
        ("d.js", "import './e.js'"),
        ("e.js", "export const value=1"),
    ]);
    let base = tempfile::tempdir().unwrap();
    let store = disk::Store::open(&root, base.path()).unwrap();
    store.publish(&root, &idx, || false).unwrap();
    let prior = store.load().unwrap().unwrap();
    fs::write(dir.path().join("c.js"), "export function store(){}").unwrap();
    let updated = Index::stage(
        &root,
        Some(&prior),
        prior.scope.clone(),
        &Mappings::new(),
        false,
        || false,
    )
    .unwrap()
    .unwrap();
    assert_eq!((updated.relinked, updated.reused_links), (3, 2));
    let fresh = Index::build(&root, prior.scope.clone(), &Mappings::new(), || false).unwrap();
    assert_eq!(
        serde_json::to_value(&fresh.graph.edges).unwrap(),
        serde_json::to_value(&updated.graph.edges).unwrap()
    );
    assert_eq!(
        serde_json::to_value(&fresh.graph.diagnostics).unwrap(),
        serde_json::to_value(&updated.graph.diagnostics).unwrap()
    );
    store.publish(&root, &updated, || false).unwrap();
    let saved = store.load().unwrap().unwrap();
    assert_eq!(saved.history.len(), 2);
    assert_eq!(saved.history[1].id, idx.revision);
    assert!(
        saved
            .graph
            .diagnostics
            .iter()
            .any(|d| d.reason == "UNRESOLVED_IMPORT_CALL")
    );
}

#[test]
fn dashboard_escapes_untrusted_labels() {
    let (_, _, mut idx) = setup(&[("a.js", "function f(){}")]);
    idx.graph.nodes.values_mut().next().unwrap().label =
        "</script><script>alert(1)</script>".into();
    let html = idx.dashboard();
    assert!(!html.contains("<script>alert"));
    assert!(html.contains(r"\u003c/script\u003e"));
    assert_eq!(html.matches("</script>").count(), 2);
}

#[test]
fn compressed_snapshot_retains_only_latest_sixteen_revisions() {
    let (dir, root, mut idx) = setup(&[("counter.js", "const value=0;")]);
    let base = tempfile::tempdir().unwrap();
    let store = disk::Store::open(&root, base.path()).unwrap();
    for number in 1..=20 {
        fs::write(
            dir.path().join("counter.js"),
            format!("const value={number};"),
        )
        .unwrap();
        idx = Index::stage(
            &root,
            Some(&idx),
            idx.scope.clone(),
            &Mappings::new(),
            false,
            || false,
        )
        .unwrap()
        .unwrap();
    }
    store.publish(&root, &idx, || false).unwrap();
    drop(store);
    let restored = disk::Store::open(&root, base.path())
        .unwrap()
        .load()
        .unwrap()
        .unwrap();
    assert_eq!(restored.history.len(), 16);
    assert_eq!(restored.history[0].id, idx.revision);
}
