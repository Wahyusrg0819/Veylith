use crate::{graph::Edge, storage::Index};
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// Ordinal evidence strength, never a probability of execution.
pub fn confidence(edge: &Edge) -> u8 {
    match edge.resolution.as_str() {
        "resolved" => 2,
        "candidate" => 1,
        _ => 0,
    }
}

impl Index {
    pub fn health(&self) -> Value {
        let mut reasons = BTreeMap::new();
        for d in &self.graph.diagnostics {
            *reasons.entry(d.reason.as_str()).or_insert(0usize) += 1;
        }
        let mut kinds = BTreeMap::new();
        for n in self.graph.nodes.values() {
            *kinds.entry(n.kind.as_str()).or_insert(0usize) += 1;
        }
        let resolved = self
            .graph
            .edges
            .iter()
            .filter(|e| confidence(e) == 2)
            .count();
        let total = self.coverage.processed + self.coverage.failed;
        json!({"files":total, "processed":self.coverage.processed, "failed":self.coverage.failed,
            "skipped":self.coverage.skipped,
            "success_percent":(total>0).then(||100.0*self.coverage.processed as f64/total as f64),
            "nodes": self.graph.nodes.len(), "kinds":kinds,"edges":self.graph.edges.len(),
            "resolved":resolved,"candidates":self.graph.edges.len()-resolved,
            "unresolved":self.graph.diagnostics.len(),"diagnostics":reasons,
            "scope":if self.scope.is_some() {"files"} else {"workspace"},
            "confidence_scale":{"resolved":2,"candidate":1,"unresolved":0}})
    }
}

pub fn compact(data: &mut Value) {
    // Keep complete ancestor lists, so truncating a branch cannot orphan evidence.
    if let Some(paths) = data["paths"].as_array_mut() {
        for row in paths {
            let Some(item) = row.as_object_mut() else {
                continue;
            };
            for key in ["cycle", "propagation_candidate"] {
                if item[key] == false {
                    item.remove(key);
                }
            }
            let mut ancestors = item.remove("path").unwrap_or(Value::Null);
            if let Some(ids) = ancestors.as_array_mut() {
                if ids.last() == Some(&item["edge"]["evidence_id"]) {
                    ids.pop();
                }
                if !ids.is_empty() {
                    item.insert("ancestors".into(), ancestors);
                }
            }
            let node = item["node_id"].clone();
            let file = item["file"].clone();
            if let Some(edge) = item.get_mut("edge").and_then(Value::as_object_mut) {
                edge.retain(|key, value| {
                    !value.is_null()
                        && !(key == "guards" && value.as_array().is_some_and(Vec::is_empty))
                        && !(matches!(key.as_str(), "to" | "from") && *value == node)
                        && !(key == "file" && *value == file)
                        && key != "source_id"
                });
            }
        }
    }
    data["compact"] = json!(true);
}

impl Index {
    /// Emit a bounded, offline snapshot. No source text, storage paths or executable project code.
    pub fn dashboard(&self) -> String {
        use std::collections::BTreeSet;
        let mut ids = BTreeSet::new();
        let mut edges = Vec::new();
        for edge in self
            .graph
            .edges
            .iter()
            .filter(|e| !matches!(e.relation.as_str(), "CONTAINS" | "DEFINES"))
            .chain(
                self.graph
                    .edges
                    .iter()
                    .filter(|e| matches!(e.relation.as_str(), "CONTAINS" | "DEFINES")),
            )
        {
            if ids.len() >= 1199 || edges.len() >= 2400 {
                break;
            }
            ids.insert(&edge.from);
            ids.insert(&edge.to);
            edges.push(json!([
                edge.from,
                edge.to,
                edge.relation,
                confidence(edge),
                edge.evidence_id,
                edge.file,
                edge.locator,
                edge.rule,
                edge.guards.len()
            ]));
        }
        for id in self.graph.nodes.keys() {
            if ids.len() >= 1200 {
                break;
            }
            ids.insert(id);
        }
        let nodes: Vec<_> = ids
            .iter()
            .map(|id| {
                let n = &self.graph.nodes[*id];
                json!([id, n.label, n.kind, n.file])
            })
            .collect();
        let data =
            json!({"revision":self.revision, "health":self.health(),"issues":self.coverage.issues,
            "history":self.history,"nodes":nodes,"edges":edges})
            .to_string()
            .replace('<', r"\u003c")
            .replace('>', r"\u003e")
            .replace('&', r"\u0026");
        include_str!("dashboard.html").replace("/*SNAPSHOT*/", &data)
    }
}
