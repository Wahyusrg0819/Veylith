//! Explicit local build reports supply facts. Their asset names are never opened.
mod adapters;
use crate::{
    graph::{Diagnostic, Evidence, Graph, Locator, id},
    source::{Result, chunk_name},
};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};

const INVALID: &str = "INVALID_BUILD_METADATA";
const LIMIT: &str = "LIMIT_EXCEEDED";
const MAX_CHUNKS: usize = 10_000;
const MAX_LINKS: usize = 50_000;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ViteChunk {
    #[serde(alias = "fileName")]
    file: String,
    #[serde(default)]
    imports: Vec<String>,
    #[serde(default)]
    dynamic_imports: Vec<String>,
}

#[derive(Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(untagged)]
enum Id {
    Number(u64),
    Name(String),
}

#[derive(Deserialize)]
struct Stats {
    chunks: Vec<WebChunk>,
    #[serde(default)]
    modules: Vec<Module>,
}

#[derive(Deserialize)]
struct WebChunk {
    id: Id,
    files: Vec<String>,
    children: Option<Vec<Id>>,
    parents: Option<Vec<Id>>,
}

#[derive(Deserialize)]
struct Module {
    id: Option<Id>,
    #[serde(default)]
    chunks: Vec<Id>,
    #[serde(default)]
    reasons: Vec<Reason>,
}

#[derive(Deserialize)]
struct Reason {
    #[serde(rename = "moduleId")]
    from: Option<Id>,
    #[serde(rename = "type")]
    kind: Option<String>,
    active: Option<bool>,
}

struct Report<'a> {
    file: &'a str,
    source: &'a str,
    graph: Graph,
    seen: BTreeSet<(String, String, &'static str)>,
    cancelled: &'a dyn Fn() -> bool,
}

pub(super) fn parse(
    file: &str,
    source: &str,
    text: &str,
    cancelled: &dyn Fn() -> bool,
) -> Result<Graph> {
    let mut report = Report {
        file,
        source,
        graph: Graph::default(),
        seen: BTreeSet::new(),
        cancelled,
    };
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    match file.rsplit('/').next().ok_or(INVALID)? {
        name if crate::source::source_map(name) => {
            let map = oxc_sourcemap::SourceMap::from_json_string(text).map_err(|_| INVALID)?;
            if map
                .get_file()
                .is_some_and(|f| Some(f) != name.strip_suffix(".map"))
            {
                return Err(INVALID);
            }
        }
        "webpack-stats.json" | "rspack-stats.json" | "stats.json" => {
            report.webpack(serde_json::from_str(text).map_err(|_| INVALID)?)?
        }
        "esbuild-meta.json" | "esbuild-metafile.json" | "metafile.json" => {
            report.esbuild(serde_json::from_str(text).map_err(|_| INVALID)?)?
        }
        "build-manifest.json" | "app-build-manifest.json" => {
            report.next(serde_json::from_str(text).map_err(|_| INVALID)?)?
        }
        "parcel-bundles.json" => report.parcel(serde_json::from_str(text).map_err(|_| INVALID)?)?,
        "rollup-bundle.json" => report.rollup(serde_json::from_str(text).map_err(|_| INVALID)?)?,
        _ => report.vite(serde_json::from_str(text).map_err(|_| INVALID)?)?,
    }
    Ok(report.graph)
}

impl Report<'_> {
    fn check(&self) -> Result<()> {
        if (self.cancelled)() {
            return Err("CANCELLED");
        }
        if self.graph.edges.len() + self.graph.diagnostics.len() >= MAX_LINKS {
            return Err(LIMIT);
        }
        Ok(())
    }

    fn node(&mut self, name: &str, pointer: String) -> Result<String> {
        self.check()?;
        if !chunk_name(name) {
            return Err(INVALID);
        }
        if self.graph.nodes.len() >= MAX_CHUNKS {
            return Err(LIMIT);
        }
        Ok(self.graph.add(
            self.source,
            self.file,
            "chunk",
            name,
            Locator::Build { pointer },
            None,
        ))
    }

    fn link(
        &mut self,
        from: Option<&String>,
        to: Option<&String>,
        relation: &'static str,
        rule: &'static str,
        pointer: String,
    ) -> Result<()> {
        self.check()?;
        let (Some(from), Some(to)) = (from, to) else {
            self.graph.diagnostics.push(Diagnostic {
                diagnostic_id: id(&[self.source, "unresolved_chunk", &pointer]),
                file: self.file.into(),
                locator: Locator::Build { pointer },
                resolution: "unresolved".into(),
                reason: "UNRESOLVED_CHUNK".into(),
            });
            return Ok(());
        };
        if self.seen.insert((from.clone(), to.clone(), relation)) {
            self.graph.connect(
                from,
                to,
                relation,
                rule,
                Evidence {
                    file: self.file,
                    source: self.source,
                    page: None,
                    locator: Locator::Build { pointer },
                },
            );
        }
        Ok(())
    }

    fn vite(&mut self, manifest: BTreeMap<String, ViteChunk>) -> Result<()> {
        let mut ids = BTreeMap::new();
        for (key, chunk) in &manifest {
            if !is_script(&chunk.file) {
                continue;
            }
            if key.is_empty()
                || key.len() > 512
                || key.starts_with('/')
                || key.contains([':', '\\'])
                || key.chars().any(char::is_control)
            {
                return Err(INVALID);
            }
            let pointer = format!("/{}", key.replace('~', "~0").replace('/', "~1"));
            let node = self.node(&chunk.file, pointer.clone())?;
            ids.insert(key.as_str(), (node, pointer));
        }
        for (key, (from, pointer)) in &ids {
            let chunk = manifest.get(*key).ok_or(INVALID)?;
            for (field, entries, relation) in [
                ("imports", &chunk.imports, "IMPORTS"),
                ("dynamicImports", &chunk.dynamic_imports, "DYNAMIC_IMPORT"),
            ] {
                for (i, target) in entries.iter().enumerate() {
                    self.link(
                        Some(from),
                        ids.get(target.as_str()).map(|(id, _)| id),
                        relation,
                        "vite_manifest",
                        format!("{pointer}/{field}/{i}"),
                    )?;
                }
            }
        }
        Ok(())
    }

    fn webpack(&mut self, stats: Stats) -> Result<()> {
        let mut ids = BTreeMap::new();
        for (i, chunk) in stats.chunks.iter().enumerate() {
            self.check()?;
            let Some(name) = chunk.files.iter().find(|name| is_script(name)) else {
                continue;
            };
            let node = self.node(name, format!("/chunks/{i}"))?;
            if ids.insert(&chunk.id, node).is_some() {
                return Err(INVALID);
            }
        }
        for (i, chunk) in stats.chunks.iter().enumerate() {
            let Some(node) = ids.get(&chunk.id) else {
                continue;
            };
            for (j, child) in chunk.children.iter().flatten().enumerate() {
                self.link(
                    Some(node),
                    ids.get(child),
                    "CHUNK_CHILD",
                    "webpack_children",
                    format!("/chunks/{i}/children/{j}"),
                )?;
            }
            for (j, parent) in chunk.parents.iter().flatten().enumerate() {
                self.link(
                    ids.get(parent),
                    Some(node),
                    "CHUNK_CHILD",
                    "webpack_parents",
                    format!("/chunks/{i}/parents/{j}"),
                )?;
            }
        }

        // A parent relation alone says nothing about the syntax that created it.
        let mut owners = BTreeMap::new();
        for module in &stats.modules {
            self.check()?;
            // Webpack emits several runtime modules with the same empty ID.
            if let Some(key) = &module.id
                && !matches!(key, Id::Name(value) if value.is_empty())
                && owners.insert(key, module.chunks.as_slice()).is_some()
            {
                return Err(INVALID);
            }
        }
        for (i, module) in stats.modules.iter().enumerate() {
            if module.chunks.is_empty() {
                continue;
            }
            for (j, reason) in module.reasons.iter().enumerate() {
                if reason.active == Some(false) {
                    continue;
                }
                let relation = match reason.kind.as_deref() {
                    Some("import()") => "DYNAMIC_IMPORT",
                    Some(
                        "harmony import specifier"
                        | "harmony side effect evaluation"
                        | "harmony export imported specifier",
                    ) => "IMPORTS",
                    _ => continue,
                };
                let origin = reason.from.as_ref().and_then(|id| owners.get(id).copied());
                let endpoints = match (origin, module.chunks.as_slice()) {
                    (Some([from]), [to]) if from == to => continue,
                    (Some([from]), [to]) => (ids.get(from), ids.get(to)),
                    _ => (None, None),
                };
                self.link(
                    endpoints.0,
                    endpoints.1,
                    relation,
                    "webpack_module_reason",
                    format!("/modules/{i}/reasons/{j}"),
                )?;
            }
        }
        Ok(())
    }
}

fn is_script(name: &str) -> bool {
    matches!(name.rsplit_once('.'), Some((_, "js" | "mjs" | "cjs")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_allowlist_and_reports_do_not_grant_file_access() {
        for name in [
            "package.json",
            "../stats.json",
            ".git/webpack-stats.json",
            "x/../vite-manifest.json",
            "https://host/stats.json",
            "manifest.json",
        ] {
            assert!(!crate::source::build_report(name), "{name}");
        }
        for name in [
            ".vite/manifest.json",
            "dist/.vite/manifest.json",
            "out/vite-manifest.json",
            "webpack-stats.json",
            "dist/stats.json",
        ] {
            assert!(crate::source::build_report(name));
            assert!(!crate::source::allowed(name));
        }
        for name in [
            "../out.js",
            "/app.js",
            "https://host/file.js",
            "a\\b.js",
            "C:/app.js",
        ] {
            let data = serde_json::json!({"app":{"file":name}});
            assert!(matches!(
                parse("vite-manifest.json", "a", &data.to_string(), &|| false),
                Err(INVALID)
            ));
        }
    }

    #[test]
    fn vite_keeps_cycles_and_reports_unresolved_references() {
        let input = r#"{
            "src/a~.js":{"file":"a.js","imports":["b"]},
            "b":{"file":"b.js","dynamicImports":["src/a~.js","missing"]},
            "css":{"file":"app.css"}
        }"#;
        let graph = parse(".vite/manifest.json", "a", input, &|| false).unwrap();
        graph.validate().unwrap();
        assert_eq!(graph.nodes.len(), 2);
        assert_eq!(graph.edges.len(), 2);
        assert_eq!(graph.diagnostics.len(), 1);
        let data: serde_json::Value = serde_json::from_str(input).unwrap();
        for edge in &graph.edges {
            let Locator::Build { pointer } = &edge.locator else {
                panic!("missing pointer")
            };
            assert!(data.pointer(pointer).is_some());
        }
        assert!(matches!(
            parse(".vite/manifest.json", "a", input, &|| true),
            Err("CANCELLED")
        ));
    }

    #[test]
    fn ambiguous_webpack_reasons_do_not_imply_dynamic_edges() {
        let stats = r#"{
            "chunks":[{"id":0,"files":["one.js"],"children":[1]},{"id":1,"files":["two.js"],"parents":[0]}],
            "modules":[{"id":"x","chunks":[0,1]},{"id":"y","chunks":[1],"reasons":[{"type":"import()","moduleId":"x"}]}]
        }"#;
        let graph = parse("stats.json", "b", stats, &|| false).unwrap();
        assert_eq!(graph.edges.len(), 1);
        assert_eq!(graph.edges[0].relation, "CHUNK_CHILD");
        assert_eq!(graph.diagnostics.len(), 1);
        let duplicate = r#"{"chunks":[{"id":1,"files":["a.js"]},{"id":1,"files":["b.js"]}]}"#;
        assert!(matches!(
            parse("stats.json", "c", duplicate, &|| false),
            Err(INVALID)
        ));
    }
}
