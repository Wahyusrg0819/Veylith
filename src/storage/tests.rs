use super::disk::Store;
use super::*;
use crate::graph::Locator;
use crate::query::Query;
use std::fs;

#[test]
fn durable_snapshot_lock_and_rollback() {
    let (dir, root, index) = fixture(&[("profile.html", PROFILE_HTML), ("profile.js", PROFILE_JS)]);
    let data = tempfile::tempdir().unwrap();
    assert!(matches!(Store::open(&root, dir.path()), Err("ROOT_DENIED")));
    let disk = Store::open(&root, data.path()).unwrap();
    assert!(disk.load().unwrap().is_none());
    assert!(matches!(
        Store::open(&root, data.path()),
        Err("WORKSPACE_BUSY")
    ));
    disk.publish(&root, &index, || false).unwrap();
    let saved = index.search(&root, "element", "Simpan", None, 10).unwrap();
    let node = saved["matches"][0]["node_id"].as_str().unwrap();
    let paths = index
        .graph
        .relationships(Query {
            event: Some("click"),
            ..query(node)
        })
        .unwrap();
    drop(disk);
    let disk = Store::open(&root, data.path()).unwrap();
    let restored = disk.load().unwrap().unwrap();
    assert_eq!(index.revision, restored.revision);
    assert_eq!(
        saved,
        restored
            .search(&root, "element", "Simpan", None, 10)
            .unwrap()
    );
    assert_eq!(
        paths,
        restored
            .graph
            .relationships(Query {
                event: Some("click"),
                ..query(node)
            })
            .unwrap()
    );
    fs::write(dir.path().join("profile.js"), "function replacement(){}").unwrap();
    assert_eq!(disk.publish(&root, &index, || false), Err("STALE_SOURCE"));
    let changed = Index::build(&root, None, &Mappings::new(), || false).unwrap();
    use std::sync::atomic::{AtomicUsize, Ordering};
    let polls = AtomicUsize::new(0);
    assert_eq!(
        disk.publish(&root, &changed, || {
            polls.fetch_add(1, Ordering::Relaxed) >= 10
        }),
        Err("CANCELLED")
    );
    drop(disk);
    let disk = Store::open(&root, data.path()).unwrap();
    let previous = disk.load().unwrap().unwrap();
    assert_eq!(previous.revision, index.revision);
    assert_eq!(previous.hashes, index.hashes);
    assert_eq!(
        previous
            .inspect(&root, node, &previous.revision, true)
            .err(),
        Some("STALE_SOURCE")
    );
}

const PROFILE_HTML: &str = include_str!("../../tests/fixtures/small/profile.html");
const PROFILE_JS: &str = include_str!("../../tests/fixtures/small/profile.js");

#[test]
fn minified_profile_retains_logical_edges_and_evidence() {
    let signature = |text: &str| {
        let (_dir, _, idx) = fixture(&[("profile.html", PROFILE_HTML), ("profile.js", text)]);
        let g = &idx.graph;
        let mut entries = vec![];
        for e in &g.edges {
            let source = &g.nodes[&e.from];
            let target = &g.nodes[&e.to];
            if let Locator::ByteRange { start, end } = e.locator {
                let part = text.get(start as usize..end as usize).unwrap();
                if e.relation == "CALLS" {
                    assert!(part.starts_with("showConfirmation("));
                }
                if e.relation == "HAS_LISTENER" {
                    assert!(part.contains("addEventListener"));
                }
            }
            entries.push((
                source.label.clone(),
                target.label.clone(),
                e.relation.clone(),
                e.resolution.clone(),
            ));
        }
        entries.sort();
        entries
    };
    let readable = signature(PROFILE_JS);
    assert!(readable.iter().any(|(_, _, r, _)| *r == "HAS_LISTENER"));
    assert!(readable.iter().any(|(_, _, r, _)| *r == "CALLS"));
    assert_eq!(
        readable,
        signature(include_str!("../../tests/fixtures/review/profile.min.js"))
    );
}

#[test]
fn review_variants_require_a_resolved_target_and_literal() {
    for (script, expected) in [
        (PROFILE_JS, Some(true)),
        (
            include_str!("../../tests/fixtures/review/different.js"),
            Some(false),
        ),
        (
            include_str!("../../tests/fixtures/review/unresolved.js"),
            None,
        ),
    ] {
        let (_dir, root, index) =
            fixture(&[("profile.html", PROFILE_HTML), ("profile.js", script)]);
        let g = &index.graph;
        let handler = g.edges.iter().find(|e| e.relation == "HANDLED_BY").unwrap();
        let calls = g
            .edges
            .iter()
            .find(|e| e.from == handler.to && e.relation == "CALLS");
        let result = calls.map(|call| {
            assert_eq!(g.nodes[&call.to].label, "showConfirmation");
            assert_eq!(call.resolution, "resolved");
            let Locator::ByteRange { start, end } = call.locator else {
                panic!()
            };
            let verified = index.verified(&root, &call.file).unwrap();
            verified.text.get(start as usize..end as usize)
                == Some(r#"showConfirmation("Profil tersimpan.")"#)
        });
        assert_eq!(result, expected);
        if expected.is_none() {
            assert!(g.diagnostics.iter().any(|d| d.reason == "UNRESOLVED_CALL"));
        }
    }
}

#[test]
fn alternative_paths_and_unknown_parameter_shapes() {
    let js = "function end(){} function left(){end()} function right(){end()} function begin(){left();right()} function unpack({cb}){cb()} unpack({cb:end});";
    let (_dir, _, index) = fixture(&[("unit.js", js)]);
    let g = &index.graph;
    let start = g.nodes.values().find(|n| n.label == "begin").unwrap();
    let result = g.relationships(query(&start.node_id)).unwrap();
    assert_eq!(
        result["paths"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|p| p["label"] == "end")
            .count(),
        2
    );
    assert!(!g.edges.iter().any(|e| e.relation == "MAY_CALL"));
    assert!(g.diagnostics.iter().any(|d| d.reason == "UNRESOLVED_CALL"));
}

fn query<'a>(node: &'a str) -> Query<'a> {
    Query {
        node,
        direction: "outgoing",
        page: None,
        event: None,
        types: None,
        depth: 6,
        max_nodes: 100,
        timeout_ms: 1000,
    }
}

#[test]
fn callback_paths_are_bound_to_the_supplying_call_in_both_directions() {
    let js = "function run(fn){if(ready)fn()}function a(){}function b(){}function x(){run(a)}function y(){run(b)}";
    let (_dir, _root, index) = fixture(&[("app.js", js)]);
    let graph = &index.graph;
    let lookup = |name: &str| {
        graph
            .nodes
            .values()
            .find(|n| n.label == name)
            .unwrap()
            .node_id
            .as_str()
    };
    for (caller, cb) in [("x", "a"), ("y", "b")] {
        let out = graph.relationships(query(lookup(caller))).unwrap();
        assert_eq!(out["paths"].as_array().unwrap().len(), 2);
        assert_eq!(out["paths"][1]["label"], cb);
        assert_eq!(out["paths"][1]["edge"]["resolution"], "candidate");
        assert_eq!(
            out["paths"][1]["edge"]["via_call_site"],
            out["paths"][0]["edge"]["call_site"]
        );
        let back = graph
            .relationships(Query {
                direction: "incoming",
                ..query(lookup(cb))
            })
            .unwrap();
        assert_eq!(back["paths"].as_array().unwrap().len(), 2);
        assert_eq!(back["paths"][1]["label"], caller);
    }
    let all = graph.relationships(query(lookup("run"))).unwrap();
    assert_eq!(all["paths"].as_array().unwrap().len(), 2);
}

#[test]
fn delegation_cycles_filters_and_reverse_lookup() {
    let html =
        r#"<div id="panel"><button id="save">Simpan</button></div><script src="app.js"></script>"#;
    let js = r##"function loop(){loop()}function report(){}function onPanel(e){if(e.target.closest("#save"))report()}
        document.getElementById("save").addEventListener("click",()=>loop());
        document.getElementById("panel").addEventListener("click",onPanel);
        document.addEventListener("change",report)"##;
    let (_dir, _root, index) = fixture(&[("page.html", html), ("app.js", js)]);
    let graph = &index.graph;
    let lookup = |name: &str| {
        graph
            .nodes
            .values()
            .find(|n| n.label == name)
            .unwrap()
            .node_id
            .as_str()
    };
    let request = || Query {
        event: Some("click"),
        ..query(lookup("Simpan"))
    };
    let out = graph.relationships(request()).unwrap();
    let paths = out["paths"].as_array().unwrap();
    assert_eq!(paths[0]["edge"]["position"], "direct");
    assert_eq!(paths[1]["edge"]["position"], "ancestor");
    assert_eq!(paths[1]["edge"]["from"], lookup("panel"));
    assert!(!paths.iter().any(|p| p["label"] == "change"));
    let report = paths.iter().find(|p| p["label"] == "report").unwrap();
    assert_eq!(report["propagation_candidate"], true);
    assert_eq!(report["depth"], 1);
    assert_eq!(report["edge"]["guards"].as_array().unwrap().len(), 1);
    assert!(paths.iter().any(|p| p["cycle"] == true));
    assert_eq!(out["more_evidence"], true);
    let back = graph
        .relationships(Query {
            direction: "incoming",
            event: Some("click"),
            ..query(lookup("report"))
        })
        .unwrap();
    assert!(
        back["paths"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["label"] == "panel")
    );
    assert!(
        !back["paths"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["label"] == "Simpan")
    );
    let bounded = graph
        .relationships(Query {
            max_nodes: 1,
            ..request()
        })
        .unwrap();
    assert_eq!(bounded["more_evidence"], true);
    assert_eq!(bounded["visited"], 1);
    let direct = graph
        .relationships(Query {
            depth: 0,
            ..request()
        })
        .unwrap();
    assert!(
        direct["paths"]
            .as_array()
            .unwrap()
            .iter()
            .all(|p| p["depth"] == 0)
    );
    let kinds = ["HAS_LISTENER".to_owned()];
    let filtered = graph
        .relationships(Query {
            types: Some(&kinds),
            ..request()
        })
        .unwrap();
    assert_eq!(filtered["paths"].as_array().unwrap().len(), 2);
    assert!(
        graph
            .relationships(Query {
                page: Some("other"),
                ..request()
            })
            .is_err()
    );
    assert!(
        graph
            .relationships(Query {
                timeout_ms: 0,
                ..request()
            })
            .is_err()
    );
}

#[test]
fn registrations_and_runtime_uncertainty() {
    let js = r#"const s=document.getElementById("save"),alias=s;
        function f(e){e.stopPropagation()}
        function init(){if(ready)alias.addEventListener("click",f,{capture:true,once:true})}
        s.onclick=()=>f(); s.onclick=function(){};s.removeEventListener("click",f);
        document.addEventListener("change",()=>{});
        document.querySelector("[").addEventListener("click",f);"#;
    let (_, _, index) = fixture(&[
        (
            "a.html",
            r#"<button id="save">Save</button><script src="a.js"></script>"#,
        ),
        ("a.js", js),
    ]);
    let g = &index.graph;
    let listeners: Vec<_> = g
        .edges
        .iter()
        .filter(|e| e.relation == "HAS_LISTENER")
        .collect();
    assert_eq!(listeners.len(), 4);
    let conditional = listeners.iter().find(|e| !e.guards.is_empty()).unwrap();
    let reg = &g.nodes[&conditional.to];
    assert_eq!((reg.capture, reg.once), (Some(true), Some(true)));
    let owner = g
        .edges
        .iter()
        .find(|e| e.relation == "REGISTERS" && e.to == reg.node_id)
        .unwrap();
    assert_eq!(g.nodes[&owner.from].label, "init");
    assert!(
        listeners
            .iter()
            .any(|e| g.nodes[&e.from].kind == "document")
    );
    for reason in [
        "PROPAGATION_MAY_STOP",
        "POSSIBLE_REMOVAL",
        "POSSIBLE_OVERWRITE",
        "INVALID_SELECTOR",
    ] {
        assert!(g.diagnostics.iter().any(|d| d.reason == reason), "{reason}");
    }
}

#[test]
fn inline_handler_requires_a_unique_page_global() {
    for (extra, expected) in [
        ("", 1),
        ("<script src='b.js'></script>", 0),
        ("<script type='module' src='b.js'></script>", 1),
    ] {
        let html = format!(
            "<button onclick='save()'>Simpan</button><script>function save(){{}}</script>{extra}"
        );
        let (_, _, index) = fixture(&[("page.html", &html), ("b.js", "function save(){}")]);
        assert_eq!(
            index
                .graph
                .edges
                .iter()
                .filter(|e| e.rule == "unique_classic_global")
                .count(),
            expected
        );
    }
    let (_, _, index) = fixture(&[(
        "page.html",
        "<button onclick='save()'></button><script type='module'>function save(){}</script>",
    )]);
    assert!(
        index
            .graph
            .diagnostics
            .iter()
            .any(|d| d.reason == "UNRESOLVED_EVENT_ATTRIBUTE")
    );
}

#[test]
fn shared_scripts_retain_their_page_and_first_match() {
    let html = r#"<form id="x"><button class="s">Simpan</button></form>
        <form id="y"><button class="s">Simpan</button></form><script src="./shared.js"></script>"#;
    let js = r#"function save(){}document.querySelector(".s").addEventListener("click",save)"#;
    let (_dir, root, index) = fixture(&[("a.html", html), ("b.html", html), ("shared.js", js)]);
    let results = index
        .search(&root, "selector", "form > .s", None, 10)
        .unwrap();
    assert_eq!(results["total"], 4);
    assert_eq!(results["matches"][0]["file"], "a.html");
    assert_eq!(results["matches"][2]["file"], "b.html");
    assert_eq!(
        index.search(&root, "element", "button", None, 10).unwrap()["total"],
        4
    );
    let listeners: Vec<_> = index
        .graph
        .edges
        .iter()
        .filter(|e| e.relation == "HAS_LISTENER")
        .collect();
    assert_eq!(listeners.len(), 2);
    for (i, edge) in listeners.iter().enumerate() {
        let first = &results["matches"][2 * i];
        assert_eq!(first["node_id"], edge.from);
        assert_eq!(edge.page_id, index.graph.nodes[&edge.to].page_id);
        let page = first["page_id"].as_str().unwrap();
        assert_eq!(
            index
                .search(&root, "text", "Simpan", Some(page), 10)
                .unwrap()["total"],
            2
        );
        let mut node = &index.graph.nodes[&edge.from];
        while let Some(parent) = &node.parent_id {
            node = &index.graph.nodes[parent];
        }
        assert_eq!(node.node_id, page);
    }
    assert_ne!(listeners[0].to, listeners[1].to);
    assert_ne!(listeners[0].evidence_id, listeners[1].evidence_id);
}

#[test]
fn inline_offsets_and_explicit_mappings() {
    let html = "💾<script>\r\nfunction a(){}\r\nfunction b(){a()}\r\n</script><script src='bundle.js'></script><script type='module' src='m.js'></script><script type='application/json'>{}</script>";
    let (_dir, root, index) = fixture(&[("page.html", html), ("local.js", "function bound(){}")]);
    let call = index
        .graph
        .edges
        .iter()
        .find(|e| e.relation == "CALLS")
        .unwrap();
    assert_eq!(call.file, "page.html");
    let Locator::ByteRange { start, end } = call.locator else {
        panic!()
    };
    assert_eq!(html.get(start as usize..end as usize), Some("a()"));
    assert_eq!(index.coverage.skipped, 2);
    let mut mappings = Mappings::new();
    mappings.insert(
        ("page.html".to_owned(), "bundle.js".to_owned()),
        "local.js".to_owned(),
    );
    let mapped = Index::build(&root, None, &mappings, || false).unwrap();
    assert_eq!(mapped.coverage.skipped, 1);
    assert_eq!(
        mapped
            .graph
            .edges
            .iter()
            .filter(|e| e.relation == "LOADS")
            .count(),
        2
    );
    assert!(
        mapped
            .graph
            .edges
            .iter()
            .any(|e| e.rule == "explicit_mapping")
    );
    assert!(
        Index::build(
            &root,
            Some(vec!["page.html".to_string()]),
            &mappings,
            || false
        )
        .is_err()
    );
    mappings.insert(
        ("page.html".to_owned(), "bundle.js".to_owned()),
        "https://invalid.example/test.js".to_owned(),
    );
    assert!(Index::build(&root, None, &mappings, || false).is_err());
}

fn fixture(files: &[(&str, &str)]) -> (tempfile::TempDir, Workspace, Index) {
    let dir = tempfile::tempdir().unwrap();
    for (path, text) in files {
        fs::write(dir.path().join(path), text).unwrap();
    }
    let root = Workspace::open(dir.path()).unwrap();
    let index = Index::build(&root, None, &Mappings::new(), || false).unwrap();
    let base = tempfile::tempdir().unwrap();
    let disk = Store::open(&root, base.path()).unwrap();
    disk.publish(&root, &index, || false).unwrap();
    let restored = disk.load().unwrap().unwrap();
    assert_same_facts(&index, &restored);
    (dir, root, restored)
}

#[test]
fn deterministic_facts_and_distinct_call_sites() {
    let (_dir, root, first) = fixture(&[
        (
            "a.html",
            r#"<button id="s">Save</button><script src="a.js"></script>"#,
        ),
        (
            "a.js",
            r#"function a(){}function h(){a();a();unknown()}document.getElementById("s").addEventListener("click",h)"#,
        ),
    ]);
    let second = Index::build(&root, None, &Mappings::new(), || false).unwrap();
    assert_ne!(first.revision, second.revision);
    for graph in [&first.graph, &second.graph] {
        assert!(graph.validate().is_ok());
        let calls: Vec<_> = graph
            .edges
            .iter()
            .filter(|edge| edge.relation == "CALLS")
            .collect();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].to, calls[1].to);
        assert_ne!(calls[0].call_site, calls[1].call_site);
        assert_ne!(calls[0].evidence_id, calls[1].evidence_id);
        assert_eq!(graph.diagnostics.len(), 1);
        assert_eq!(graph.diagnostics[0].resolution, "unresolved");
        let listener = graph
            .edges
            .iter()
            .find(|e| e.relation == "HAS_LISTENER")
            .unwrap();
        assert_eq!(listener.position.as_deref(), Some("direct"));
        assert_eq!(listener.resolution, "resolved");
        assert!(listener.guards.is_empty());
    }
    let facts = |g: &Graph| serde_json::to_value((&g.nodes, &g.edges, &g.diagnostics)).unwrap();
    assert_eq!(facts(&first.graph), facts(&second.graph));
}

#[test]
fn utf8_bom_crlf_entities_and_implicit_elements() {
    let js = "\u{feff}/*é💾*/\r\nfunction a(){}function h(){a()}";
    let (dir, root, mut index) = fixture(&[
        (
            "broken.html",
            "<table><tr><td><button id='a&amp;b'>Café 💾</button>",
        ),
        ("bundle.js", js),
    ]);
    let graph = &index.graph;
    let edge = graph.edges.iter().find(|e| e.relation == "CALLS").unwrap();
    let Locator::ByteRange { start, end } = edge.locator else {
        panic!()
    };
    assert_eq!(js.get(start as usize..end as usize), Some("a()"));
    let nodes = &graph.nodes;
    let button = nodes.values().find(|n| n.label == "Café 💾").unwrap();
    assert!(matches!(&button.locator,Locator::Structural{id:Some(id),..} if id=="a&b"));
    let implicit = nodes
        .values()
        .find(|n| matches!(&n.locator,Locator::Structural{tag,..} if tag=="tbody"))
        .unwrap();
    assert!(
        index
            .inspect(&root, &implicit.node_id, &index.revision, true)
            .unwrap()
            .get("snippet")
            .is_none()
    );
    let key = edge.from.clone();
    let node = index.graph.nodes.get_mut(&key).unwrap();
    node.locator = Locator::ByteRange { start: 0, end: 1 };
    assert_eq!(
        index.inspect(&root, &key, &index.revision, true).err(),
        Some("STALE_SOURCE")
    );
    index.graph.nodes.get_mut(&key).unwrap().locator = Locator::ByteRange { start, end };
    fs::write(dir.path().join("bundle.js"), "changed").unwrap();
    assert_eq!(
        index.inspect(&root, &key, &index.revision, true).err(),
        Some("STALE_SOURCE")
    );
}

fn assert_same_facts(a: &Index, b: &Index) {
    let facts = |i: &Index| {
        serde_json::to_value((
            &i.hashes,
            &i.graph.nodes,
            &i.graph.edges,
            &i.graph.outgoing,
            &i.graph.incoming,
            &i.graph.diagnostics,
            &i.dependents,
            &i.reports,
            &i.coverage,
            &i.units,
        ))
        .unwrap()
    };
    assert_eq!(facts(a), facts(b));
}

#[test]
fn incremental_updates_match_clean_rebuild() {
    let (dir, root, mut index) = fixture(&[
        ("a.html", PROFILE_HTML),
        ("b.html", PROFILE_HTML),
        ("c.html", "<p>Other</p>"),
        ("lib.js", "function other(){}"),
    ]);
    let data = tempfile::tempdir().unwrap();
    let disk = Store::open(&root, data.path()).unwrap();
    let mappings = Mappings::new();
    for (path, change, expected) in [
        (
            "profile.js",
            Some(PROFILE_JS),
            vec!["profile.js", "a.html", "b.html"],
        ),
        (
            "a.html",
            Some("<button id='save'>A</button><script src='profile.js'></script>"),
            vec!["a.html"],
        ),
        (
            "profile.js",
            Some("function invalid("),
            vec!["profile.js", "a.html", "b.html"],
        ),
        (
            "profile.js",
            Some(PROFILE_JS),
            vec!["profile.js", "a.html", "b.html"],
        ),
        (
            "profile.js",
            Some("function save(){}"),
            vec!["profile.js", "a.html", "b.html"],
        ),
        ("profile.js", None, vec!["a.html", "b.html"]),
        ("lib.js", None, vec!["rename.js"]),
    ] {
        let target = dir.path().join(path);
        if let Some(code) = change {
            fs::write(target, code).unwrap();
        } else if path == "lib.js" {
            fs::rename(target, dir.path().join("rename.js")).unwrap();
        } else {
            fs::remove_file(target).unwrap();
        }
        let next = Index::stage(&root, Some(&index), None, &mappings, false, || false)
            .unwrap()
            .unwrap();
        assert_eq!(next.recalculated, expected);
        assert_ne!(index.revision, next.revision);
        let rebuilt = Index::build(&root, None, &mappings, || false).unwrap();
        assert_same_facts(&rebuilt, &next);
        disk.publish(&root, &next, || false).unwrap();
        index = disk.load().unwrap().unwrap();
        assert_same_facts(&rebuilt, &index);
        assert!(
            Index::stage(&root, Some(&index), None, &mappings, false, || false)
                .unwrap()
                .is_none()
        );
    }
}

#[test]
fn restricted_update_preserves_other_sources_and_checks_mapping_changes() {
    let (dir, root, old) = fixture(&[
        ("form.html", PROFILE_HTML),
        ("x.js", PROFILE_JS),
        ("other.js", "function extra(){}"),
    ]);
    let mut mappings = Mappings::new();
    mappings.insert(
        ("form.html".to_owned(), "./profile.js".to_owned()),
        "x.js".to_owned(),
    );
    let next = Index::stage(&root, Some(&old), None, &mappings, false, || false)
        .unwrap()
        .unwrap();
    assert_eq!(next.recalculated, ["form.html"]);
    fs::write(dir.path().join("x.js"), "function broken(").unwrap();
    let subset = Some(vec!["x.js".to_owned()]);
    let update = Index::stage(&root, Some(&next), subset, &mappings, false, || false)
        .unwrap()
        .unwrap();
    assert_eq!(update.recalculated, ["x.js", "form.html"]);
    assert_eq!(update.coverage.failed, 1);
    assert!(
        !update
            .graph
            .edges
            .iter()
            .any(|e| e.relation == "HAS_LISTENER")
    );
    assert_same_facts(
        &update,
        &Index::build(&root, None, &mappings, || false).unwrap(),
    );
}

#[test]
fn cancellation_boundaries_and_invalid_evidence_preserve_the_snapshot() {
    let (dir, root, index) = fixture(&[("a.js", "function ok(){}")]);
    let base = tempfile::tempdir().unwrap();
    let disk = Store::open(&root, base.path()).unwrap();
    disk.publish(&root, &index, || false).unwrap();
    let mut invalid = index.clone();
    invalid.graph.nodes.values_mut().next().unwrap().locator = Locator::ByteRange {
        start: 0,
        end: 9000,
    };
    assert_eq!(
        disk.publish(&root, &invalid, || false),
        Err("INVALID_INDEX")
    );
    fs::write(
        dir.path().join("a.js"),
        format!("/*{}*/function next(){{}}", "x".repeat(600_000)),
    )
    .unwrap();
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
    let calls = AtomicUsize::new(0);
    let poll = || {
        calls.fetch_add(1, Relaxed);
        false
    };
    let mut next = Index::build(&root, None, &Mappings::new(), poll).unwrap();
    let total = calls.load(Relaxed);
    assert!(total >= 8);
    for stop in [4, total - 2, total] {
        calls.store(0, Relaxed);
        assert_eq!(
            Index::build(&root, None, &Mappings::new(), || {
                poll();
                calls.load(Relaxed) >= stop
            })
            .err(),
            Some("CANCELLED")
        );
    }
    calls.store(0, Relaxed);
    disk.publish(&root, &next, poll).unwrap();
    let count = calls.load(Relaxed);
    calls.store(0, Relaxed);
    let published = next.revision.clone();
    next.revision = "cancelled".into();
    assert_eq!(
        disk.publish(&root, &next, || {
            poll();
            calls.load(Relaxed) >= count
        }),
        Err("CANCELLED")
    );
    assert_eq!(disk.load().unwrap().unwrap().revision, published);
}

#[test]
fn no_manifest_runtime_candidates_use_registered_chunks_only() {
    let (dir, root, first) = fixture(&[
        (
            "main.js",
            r#"(self.webpackChunk_N_E=self.webpackChunk_N_E||[]).push([[1],{1:(a,b,r)=>{r.e(42);other.e(42);function x(r){r.e(42)}}}]);"#,
        ),
        (
            "feature.js",
            r#"(self.webpackChunk_N_E=self.webpackChunk_N_E||[]).push([[42],{}]);"#,
        ),
        (
            "unrelated.js",
            r#"(self.webpackChunk_D=self.webpackChunk_D||[]).push([[42],{}]);"#,
        ),
        (
            "turbo.js",
            r#"(globalThis.TURBOPACK=globalThis.TURBOPACK||[]).push(["static/main.js",{},{otherChunks:["static/chunks/dep.js"]}])"#,
        ),
        (
            "turbo-dep.js",
            r#"globalThis.TURBOPACK.push(["static/chunks/dep.js",{}])"#,
        ),
        ("parcel.js", r#"parcelRequire123.load("./feature.js")"#),
        (
            "c.cjs",
            r#"require("./feature.js");function x(require){require("./other.js")}"#,
        ),
        (
            "noise.js",
            r#"/*import("./feature.js")*/const x='import("./feature.js")';a.e(42)"#,
        ),
    ]);
    assert_eq!(first.coverage.failed, 0);
    let candidates: Vec<_> = first
        .graph
        .edges
        .iter()
        .filter(|e| e.resolution == "candidate")
        .collect();
    assert_eq!(candidates.len(), 4, "{candidates:?}");
    for (file, target) in [
        ("main.js", "feature.js"),
        ("turbo.js", "turbo-dep.js"),
        ("parcel.js", "feature.js"),
        ("c.cjs", "feature.js"),
    ] {
        let edge = candidates.iter().find(|e| e.file == file).unwrap();
        assert_eq!(first.graph.nodes[&edge.to].file, target);
        assert!(matches!(edge.locator, Locator::ByteRange { .. }));
    }
    fs::write(
        dir.path().join("duplicate.js"),
        "self.webpackChunk_N_E.push([[42],{}])",
    )
    .unwrap();
    let next = Index::stage(&root, Some(&first), None, &Mappings::new(), false, || false)
        .unwrap()
        .unwrap();
    assert!(!next.graph.edges.iter().any(|e| e.rule == "webpack_ensure"));
    assert_eq!(next.coverage.skipped, 1);
    assert_same_facts(
        &next,
        &Index::build(&root, None, &Mappings::new(), || false).unwrap(),
    );
}

#[test]
fn framework_loader_paths_are_candidates_and_do_not_invent_components() {
    let (_, _, index) = fixture(&[
        (
            "routes.js",
            r#"const A=React.lazy(()=>import("./a.js")),B=defineAsyncComponent(()=>import("./a.js")),C=dynamic(()=>import("./a.js"));const routes=[{path:"/one",Component:A},{path:"/two",component:B},{path:"/three",loadComponent:()=>import("./a.js").then(m=>m.View)},{path:"/four",lazy:()=>import("./a.js")},{path:"/ambiguous",component:()=>flag?import("./a.js"):import("./b.js")}]"#,
        ),
        ("a.js", "export function View(){}"),
        ("b.js", ""),
    ]);
    let edges = &index.graph.edges;
    assert_eq!(
        edges
            .iter()
            .filter(|e| e.relation == "ROUTE_COMPONENT")
            .count(),
        4
    );
    assert_eq!(
        edges.iter().filter(|e| e.relation == "LAZY_CHUNK").count(),
        5
    );
    assert!(
        edges
            .iter()
            .filter(|e| matches!(e.relation.as_str(), "ROUTE_COMPONENT" | "LAZY_CHUNK"))
            .all(|e| e.resolution == "candidate")
    );
    assert!(
        !index
            .graph
            .nodes
            .values()
            .any(|n| n.kind == "route" && n.label == "/ambiguous")
    );
}

#[test]
fn computed_and_out_of_scope_imports_are_not_followed() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("main.js"),r#"import{f}from"./dep.js";function x(f){f()}function y(){f()}import(`./${page}.js`);import("https://example.invalid/a.js");import("../b.js")"#).unwrap();
    fs::write(dir.path().join("dep.js"), "export function f(){}").unwrap();
    let root = Workspace::open(dir.path()).unwrap();
    let index = Index::build(
        &root,
        Some(vec!["main.js".into()]),
        &Mappings::new(),
        || false,
    )
    .unwrap();
    assert_eq!(index.hashes.len(), 1);
    assert_eq!(index.coverage.skipped, 4);
    assert!(
        index
            .graph
            .edges
            .iter()
            .all(|e| !matches!(e.relation.as_str(), "IMPORTS" | "DYNAMIC_IMPORT" | "CALLS"))
    );
    let expanded = Index::stage(
        &root,
        Some(&index),
        Some(vec!["dep.js".into()]),
        &Mappings::new(),
        false,
        || false,
    )
    .unwrap()
    .unwrap();
    let calls: Vec<_> = expanded
        .graph
        .edges
        .iter()
        .filter(|e| e.rule == "esm_binding")
        .collect();
    assert_eq!(calls.len(), 1);
    assert_eq!(expanded.graph.nodes[&calls[0].from].label, "y");
    assert_eq!(expanded.coverage.skipped, 3);
}

#[test]
fn label_indexes_match_scan_for_short_unicode_and_repeated_trigrams() {
    let (_dir, root, index) = fixture(&[(
        "test.js",
        "function AAAAAA(){}function Über(){}function über2(){}",
    )]);
    for query in ["a", "aa", "aaaa", "über", "ÜB", "notThere"] {
        let n = index
            .graph
            .nodes
            .values()
            .filter(|n| n.label.to_lowercase().contains(&query.to_lowercase()))
            .count();
        assert_eq!(
            index.search(&root, "text", query, None, 10).unwrap()["total"],
            n
        );
    }
    assert_eq!(
        index.search(&root, "symbol", "Über", None, 10).unwrap()["total"],
        1
    );
    assert_eq!(
        index.search(&root, "symbol", "über", None, 10).unwrap()["total"],
        0
    );
}

#[test]
fn all_499_dynamic_imports_have_the_expected_target_and_byte_range() {
    let dir = tempfile::tempdir().unwrap();
    let mut scripts = BTreeMap::new();
    for i in 0..500 {
        let file = format!("app{i}.js");
        let mut text = format!("function click{i}(){{return {i}}}");
        if i < 499 {
            text.push_str(&format!(r#";import("./app{}.js")"#, i + 1));
        }
        fs::write(dir.path().join(&file), &text).unwrap();
        scripts.insert(file, text);
    }
    let root = Workspace::open(dir.path()).unwrap();
    let index = Index::build(&root, None, &Mappings::new(), || false).unwrap();
    assert_eq!(index.coverage.processed, 500);
    assert_eq!(index.coverage.skipped, 0);
    let mut remaining: BTreeSet<_> = (0..499).map(|i| format!("app{i}.js")).collect();
    for edge in index
        .graph
        .edges
        .iter()
        .filter(|e| e.relation == "DYNAMIC_IMPORT")
    {
        let from = &index.graph.nodes[&edge.from].file;
        let to = &index.graph.nodes[&edge.to].file;
        assert_eq!(&edge.file, from);
        assert!(remaining.remove(from));
        let Locator::ByteRange { start, end } = edge.locator else {
            panic!("missing range")
        };
        assert_eq!(
            &scripts[from][start as usize..end as usize],
            format!(r#"import("./{to}")"#)
        );
        assert_eq!(edge.resolution, "resolved");
    }
    assert!(remaining.is_empty());
}
