use super::*;

#[derive(Deserialize)]
pub(super) struct Meta {
    outputs: BTreeMap<String, Output>,
}
#[derive(Deserialize)]
struct Output {
    imports: Vec<Import>,
}
#[derive(Deserialize)]
struct Import {
    path: String,
    kind: String,
    #[serde(default)]
    external: bool,
}
#[derive(Deserialize)]
pub(super) struct Pages {
    pages: BTreeMap<String, Vec<String>>,
}
#[derive(Deserialize)]
pub(super) struct Parcels {
    bundles: Vec<Bundle>,
}
#[derive(Deserialize)]
struct Bundle {
    name: String,
    references: Vec<String>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Rollup {
    file_name: String,
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    imports: Vec<String>,
    #[serde(default)]
    dynamic_imports: Vec<String>,
}

fn escape(s: &str) -> String {
    s.replace('~', "~0").replace('/', "~1")
}

impl Report<'_> {
    pub(super) fn esbuild(&mut self, meta: Meta) -> Result<()> {
        let mut ids = BTreeMap::new();
        for key in meta.outputs.keys().filter(|key| is_script(key)) {
            ids.insert(key, self.node(key, format!("/outputs/{}", escape(key)))?);
        }
        for (key, from) in &ids {
            for (i, item) in meta.outputs[*key].imports.iter().enumerate() {
                let relation = match item.kind.as_str() {
                    "import-statement" | "require-call" => "IMPORTS",
                    "dynamic-import" => "DYNAMIC_IMPORT",
                    _ => continue,
                };
                let to = if item.external {
                    None
                } else {
                    ids.get(&item.path)
                };
                self.link(
                    Some(from),
                    to,
                    relation,
                    "esbuild_metafile",
                    format!("/outputs/{}/imports/{i}/path", escape(key)),
                )?;
            }
        }
        Ok(())
    }

    pub(super) fn rollup(&mut self, chunks: BTreeMap<String, Rollup>) -> Result<()> {
        let mut ids = BTreeMap::new();
        for (key, item) in &chunks {
            if item.kind == "asset" {
                continue;
            }
            if item.kind != "chunk" || key != &item.file_name {
                return Err(INVALID);
            }
            ids.insert(key, self.node(key, format!("/{}", escape(key)))?);
        }
        for (key, from) in &ids {
            let item = &chunks[*key];
            for (field, values, relation) in [
                ("imports", &item.imports, "IMPORTS"),
                ("dynamicImports", &item.dynamic_imports, "DYNAMIC_IMPORT"),
            ] {
                for (i, name) in values.iter().enumerate() {
                    self.link(
                        Some(from),
                        ids.get(name),
                        relation,
                        "rollup_bundle",
                        format!("/{}/{field}/{i}", escape(key)),
                    )?;
                }
            }
        }
        Ok(())
    }

    // Normalized projection of Parcel's bundle graph, not an internal cache format.
    pub(super) fn parcel(&mut self, report: Parcels) -> Result<()> {
        let mut ids = BTreeMap::new();
        for (i, b) in report.bundles.iter().enumerate() {
            if is_script(&b.name)
                && ids
                    .insert(&b.name, self.node(&b.name, format!("/bundles/{i}"))?)
                    .is_some()
            {
                return Err(INVALID);
            }
        }
        for (i, b) in report.bundles.iter().enumerate() {
            let Some(from) = ids.get(&b.name) else {
                continue;
            };
            for (j, target) in b.references.iter().enumerate() {
                if is_script(target) {
                    self.link(
                        Some(from),
                        ids.get(target),
                        "CHUNK_CHILD",
                        "parcel_reference",
                        format!("/bundles/{i}/references/{j}"),
                    )?;
                }
            }
        }
        Ok(())
    }

    pub(super) fn next(&mut self, pages: Pages) -> Result<()> {
        let mut ids = BTreeMap::new();
        for (route, files) in pages.pages {
            self.check()?;
            if route.is_empty() || route.len() > 512 || route.chars().any(char::is_control) {
                return Err(INVALID);
            }
            if self.graph.nodes.len() >= MAX_CHUNKS {
                return Err(LIMIT);
            }
            let pointer = format!("/pages/{}", escape(&route));
            let from = self.graph.add(
                self.source,
                self.file,
                "route",
                &route,
                Locator::Build {
                    pointer: pointer.clone(),
                },
                None,
            );
            for (i, name) in files.into_iter().enumerate() {
                if !is_script(&name) {
                    continue;
                }
                let at = format!("{pointer}/{i}");
                if !ids.contains_key(&name) {
                    ids.insert(name.clone(), self.node(&name, at.clone())?);
                }
                self.link(Some(&from), ids.get(&name), "ROUTE_CHUNK", "next_pages", at)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn explicit_formats_keep_report_scoped_json_pointers() {
        for (file, data, rel) in [
            (
                "metafile.json",
                json!({"outputs":{"dist/main.js":{"imports":[{"path":"dist/lazy.js","kind":"dynamic-import"}]},"dist/lazy.js":{"imports":[]}}}),
                "DYNAMIC_IMPORT",
            ),
            (
                "rollup-bundle.json",
                json!({"a.js":{"fileName":"a.js","type":"chunk","imports":["b.js"]},"b.js":{"fileName":"b.js","type":"chunk"},"a.css":{"fileName":"a.css","type":"asset"}}),
                "IMPORTS",
            ),
            (
                "parcel-bundles.json",
                json!({"bundles":[{"name":"a.js","references":["b.js"]},{"name":"b.js","references":[]}]}),
                "CHUNK_CHILD",
            ),
            (
                "rspack-stats.json",
                json!({"chunks":[{"id":0,"files":["a.js"],"children":[1]},{"id":1,"files":["b.js"]}]}),
                "CHUNK_CHILD",
            ),
            (
                "app-build-manifest.json",
                json!({"pages":{"/profile/page":["a.js","main.css"]}}),
                "ROUTE_CHUNK",
            ),
            (
                "build-manifest.json",
                json!({"pages":{"/profile":["a.js"]}}),
                "ROUTE_CHUNK",
            ),
        ] {
            assert!(crate::source::build_report(file));
            assert!(!crate::source::allowed(file));
            let graph = parse(file, "test", &data.to_string(), &|| false).unwrap();
            graph.validate().unwrap();
            assert_eq!(graph.edges.len(), 1);
            let edge = &graph.edges[0];
            assert_eq!(edge.relation, rel);
            let Locator::Build { pointer } = &edge.locator else {
                panic!()
            };
            assert!(data.pointer(pointer).is_some());
        }
    }

    #[test]
    fn esbuild_external_modules_do_not_link_and_malformed_metadata_is_rejected() {
        let data = r#"{"outputs":{"a.js":{"imports":[{"path":"a.js","kind":"import-statement","external":true}]}}}"#;
        let graph = parse("esbuild-meta.json", "test", data, &|| false).unwrap();
        assert!(graph.edges.is_empty());
        assert_eq!(graph.diagnostics.len(), 1);
        for (file, content) in [
            (
                "rollup-bundle.json",
                r#"{"b.js":{"type":"chunk","fileName":"a.js"}}"#,
            ),
            ("build-manifest.json", r#"{"pages":{"/":["../a.js"]}}"#),
            (
                "parcel-bundles.json",
                r#"{"bundles":[{"name":"a.js","references":[]},{"name":"a.js","references":[]}]}"#,
            ),
        ] {
            assert!(matches!(
                parse(file, "test", content, &|| false),
                Err(INVALID)
            ));
        }
    }
}
