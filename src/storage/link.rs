//! Recreate cross-file edges after each update, outside the reusable per-file ranges.
//! A reference can only select an existing parsed unit. It never causes a file read.
use super::Index;
use crate::{
    analysis::modules::Kind,
    graph::{Evidence, Locator},
    source::{self, Result},
};
use std::collections::{BTreeMap, BTreeSet};

fn relative(file: &str, specifier: &str) -> Option<String> {
    if !specifier.starts_with("./") && !specifier.starts_with("../") {
        return None;
    }
    source::script_path(file, specifier)
}

fn unique<'a>(candidates: impl Iterator<Item = &'a str>) -> Option<&'a str> {
    let mut candidates = candidates;
    let first = candidates.next()?;
    candidates.all(|p| p == first).then_some(first)
}

impl Index {
    fn exported(&self, file: &str, path: &str, name: &str) -> Option<&str> {
        let mut target = relative(file, path)?;
        let mut symbol = name;
        for _ in 0..32 {
            let module = &self.units.get(&target)?.1.module;
            if let Some(id) = module.exports.get(symbol) {
                return Some(id);
            }
            let (next, forwarded) = module.forwards.get(symbol)?;
            target = relative(&target, next)?;
            symbol = forwarded;
        }
        None
    }

    pub(super) fn link(&mut self, cancelled: &dyn Fn() -> bool) -> Result<()> {
        let chunks: BTreeMap<_, _> = self
            .graph
            .nodes
            .values()
            .filter(|n| n.kind == "chunk" && matches!(n.locator, Locator::ByteRange { .. }))
            .map(|n| (n.file.clone(), n.node_id.clone()))
            .collect();
        let mut ids = BTreeMap::<&str, Vec<(&str, &str)>>::new();
        let mut aliases = BTreeMap::<&str, BTreeSet<&str>>::new();
        for (file, (_, unit)) in &self.units {
            for (group, key) in &unit.module.registrations {
                ids.entry(key).or_default().push((group, file));
            }
            aliases.entry(file).or_default().insert(file);
            for name in &unit.module.aliases {
                aliases.entry(name).or_default().insert(file);
            }
        }
        let mut remaining = 50_000usize;
        for (file, (source, unit)) in &self.units {
            if cancelled() {
                return Err("CANCELLED");
            }
            let module = &unit.module;
            let from = chunks.get(file).ok_or("INVALID_GRAPH")?;
            let evidence = |span: [u32; 2]| Evidence {
                file,
                source,
                page: None,
                locator: span.into(),
            };
            let count = module.references.len()
                + module.runtime.len()
                + module.calls.len()
                + module.lazy.len();
            remaining = remaining.checked_sub(count).ok_or("LIMIT_EXCEEDED")?;
            let mut missing = 0;
            for r in &module.references {
                let spec = r.specifier.as_deref().unwrap_or("");
                let (relation, rule, candidate) = match r.kind {
                    Kind::Import => ("IMPORTS", "esm_import", false),
                    Kind::Dynamic => ("DYNAMIC_IMPORT", "esm_dynamic_import", false),
                    Kind::Require => ("IMPORTS", "commonjs_require", true),
                    Kind::Parcel => ("CHUNK_CHILD", "parcel_load", true),
                    Kind::Turbo => ("CHUNK_CHILD", "turbopack_other_chunks", true),
                };
                let mut path = relative(file, spec);
                if matches!(r.kind, Kind::Turbo | Kind::Parcel)
                    && path.is_none()
                    && let Some(files) = aliases.get(spec)
                    && files.len() == 1
                {
                    path = files.first().map(|v| v.to_string());
                }
                if let Some(to) = path.and_then(|p| chunks.get(&p)) {
                    let edge = self
                        .graph
                        .connect(from, to, relation, rule, evidence(r.span));
                    if candidate {
                        edge.resolution = "candidate".into();
                    }
                    edge.guards.clone_from(&r.guards);
                } else {
                    missing += 1;
                    self.graph
                        .unresolved(file, source, r.span, "UNRESOLVED_CHUNK");
                }
            }
            for (key, span) in &module.runtime {
                let target = unique(
                    ids.get(key.as_str())
                        .into_iter()
                        .flatten()
                        .filter(|(group, _)| {
                            module.registrations.is_empty()
                                || module.registrations.iter().any(|(g, _)| g == group)
                        })
                        .map(|(_, file)| *file),
                );
                if let Some(to) = target.and_then(|p| chunks.get(p)) {
                    self.graph
                        .connect(from, to, "CHUNK_CHILD", "webpack_ensure", evidence(*span))
                        .resolution = "candidate".into();
                } else {
                    missing += 1;
                    self.graph
                        .unresolved(file, source, *span, "UNRESOLVED_CHUNK");
                }
            }
            for (component, spec, span) in &module.lazy {
                if let Some(to) = relative(file, spec).and_then(|p| chunks.get(&p)) {
                    self.graph
                        .connect(component, to, "LAZY_CHUNK", "lazy_loader", evidence(*span))
                        .resolution = "candidate".into();
                }
            }
            for call in &module.calls {
                if let Some(to) = self
                    .exported(file, &call.path, &call.name)
                    .map(str::to_owned)
                {
                    let edge = self.graph.connect(
                        &call.owner,
                        &to,
                        "CALLS",
                        "esm_binding",
                        evidence(call.span),
                    );
                    edge.guards.clone_from(&call.guards);
                } else {
                    self.graph
                        .unresolved(file, source, call.span, "UNRESOLVED_IMPORT_CALL");
                }
            }
            if missing > 0 {
                self.coverage.skipped += missing;
                self.coverage.issue(file, "UNRESOLVED_CHUNK");
            }
        }
        Ok(())
    }
}
