use crate::source::{Result, digest};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub type Range = [u32; 2];

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Guard {
    pub span: Range,
    pub negated: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Locator {
    Build {
        pointer: String,
    },
    ByteRange {
        start: u32,
        end: u32,
    },
    Structural {
        order: usize,
        tag: String,
        id: Option<String>,
        parent: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        attribute: Option<String>,
    },
}

impl From<Range> for Locator {
    fn from([start, end]: Range) -> Self {
        Self::ByteRange { start, end }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Node {
    pub node_id: String,
    pub source_id: String,
    pub kind: String,
    pub file: String,
    pub label: String,
    pub locator: Locator,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub page_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scope_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub function_kind: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parameters: Vec<Option<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub capture: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub once: Option<bool>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Edge {
    pub from: String,
    pub to: String,
    pub relation: String,
    pub evidence_id: String,
    pub source_id: String,
    pub file: String,
    pub locator: Locator,
    pub rule: String,
    pub resolution: String,
    pub page_id: Option<String>,
    pub guards: Vec<Guard>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub call_site: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub via_call_site: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub via_evidence_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub argument: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub position: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Diagnostic {
    pub diagnostic_id: String,
    pub file: String,
    pub locator: Locator,
    pub reason: String,
    pub resolution: String,
}

#[derive(Clone, Default)]
pub struct Graph {
    pub nodes: BTreeMap<String, Node>,
    pub edges: Vec<Edge>,
    pub outgoing: BTreeMap<String, Vec<usize>>,
    pub incoming: BTreeMap<String, Vec<usize>>,
    pub diagnostics: Vec<Diagnostic>,
}

pub fn id(parts: &[&str]) -> String {
    digest(parts.join("\0").as_bytes())[..24].to_owned()
}

impl Graph {
    pub fn unresolved(&mut self, file: &str, source: &str, span: Range, reason: &'static str) {
        self.diagnostics.push(Diagnostic {
            diagnostic_id: id(&[source, reason, &format!("{}:{}", span[0], span[1])]),
            file: file.into(),
            locator: span.into(),
            reason: reason.into(),
            resolution: "unresolved".into(),
        });
    }

    pub fn validate(&self) -> Result<()> {
        for edge in &self.edges {
            let from = self.nodes.get(&edge.from).ok_or("INVALID_GRAPH")?;
            let to = self.nodes.get(&edge.to).ok_or("INVALID_GRAPH")?;
            if !valid_endpoints(&edge.relation, &from.kind, &to.kind)
                || (matches!(from.kind.as_str(), "chunk" | "route" | "component")
                    && (edge.source_id != from.source_id
                        || edge.file != from.file
                        || !match (&from.locator, &to.locator, &edge.locator) {
                            (
                                Locator::Build { .. },
                                Locator::Build { .. },
                                Locator::Build { .. },
                            ) => from.source_id == to.source_id && from.file == to.file,
                            (
                                Locator::ByteRange { .. },
                                Locator::ByteRange { .. },
                                Locator::ByteRange { .. },
                            ) => true,
                            _ => false,
                        }))
                || edge.resolution == "unresolved"
                || (edge.relation == "MAY_CALL"
                    && (edge.via_call_site.is_none() || edge.resolution != "candidate"))
                || edge.evidence_id.is_empty()
                || [from, to]
                    .iter()
                    .any(|n| n.page_id.is_some() && n.page_id != edge.page_id)
            {
                return Err("INVALID_GRAPH");
            }
        }
        Ok(())
    }

    pub fn add(
        &mut self,
        source: &str,
        file: &str,
        kind: &'static str,
        label: &str,
        locator: Locator,
        page: Option<&str>,
    ) -> String {
        let key = match &locator {
            Locator::Build { pointer } => pointer.clone(),
            Locator::ByteRange { start, end } => format!("{start}:{end}"),
            Locator::Structural { order, .. } => order.to_string(),
        };
        let node_id = if matches!(kind, "unit" | "page") {
            source.to_owned()
        } else {
            id(&[source, kind, &key, page.unwrap_or("")])
        };
        self.nodes.insert(
            node_id.clone(),
            Node {
                node_id: node_id.clone(),
                source_id: source.into(),
                kind: kind.into(),
                file: file.into(),
                label: label
                    .chars()
                    .take(if matches!(kind, "chunk" | "route" | "component") {
                        512
                    } else {
                        120
                    })
                    .collect(),
                locator,
                page_id: page.map(str::to_owned),
                parent_id: None,
                scope_id: None,
                function_kind: None,
                parameters: vec![],
                capture: None,
                once: None,
            },
        );
        node_id
    }

    pub fn connect(
        &mut self,
        from: &str,
        to: &str,
        relation: &'static str,
        rule: &'static str,
        evidence: Evidence<'_>,
    ) -> &mut Edge {
        let key = match &evidence.locator {
            Locator::Build { pointer } => pointer.clone(),
            Locator::ByteRange { start, end } => format!("{start}:{end}"),
            Locator::Structural { order, .. } => format!("dom:{order}"),
        };
        let edge = Edge {
            from: from.into(),
            to: to.into(),
            relation: relation.into(),
            rule: rule.into(),
            resolution: "resolved".into(),
            evidence_id: id(&[from, to, rule, &key]),
            source_id: evidence.source.into(),
            file: evidence.file.into(),
            locator: evidence.locator,
            page_id: evidence.page.map(str::to_owned),
            guards: vec![],
            call_site: matches!(relation, "CALLS" | "PASSES_FUNCTION" | "MAY_CALL")
                .then(|| id(&[evidence.source, "site", &key])),
            via_call_site: None,
            via_evidence_id: None,
            argument: None,
            position: (relation == "HAS_LISTENER").then(|| "direct".into()),
        };
        self.push_edge(edge)
    }

    pub fn push_edge(&mut self, edge: Edge) -> &mut Edge {
        let offset = self.edges.len();
        self.outgoing
            .entry(edge.from.clone())
            .or_default()
            .push(offset);
        self.incoming
            .entry(edge.to.clone())
            .or_default()
            .push(offset);
        self.edges.push_mut(edge)
    }
}

fn valid_endpoints(relation: &str, from: &str, to: &str) -> bool {
    matches!(
        (relation, from, to),
        ("LOADS", "page", "unit")
            | (
                "IMPORTS" | "DYNAMIC_IMPORT" | "CHUNK_CHILD",
                "chunk",
                "chunk"
            )
            | ("ROUTE_CHUNK", "route", "chunk")
            | ("ROUTE_COMPONENT", "route", "component")
            | ("LAZY_CHUNK", "component", "chunk")
            | ("PARENT_OF", "page" | "element", "element")
            | (
                "DEFINES" | "CALLS" | "PASSES_FUNCTION",
                "unit" | "function",
                "function"
            )
            | ("SELECTS", "unit" | "function", "element")
            | ("HAS_LISTENER", "element" | "document", "registration")
            | ("HANDLED_BY", "registration", "function")
            | ("REGISTERS", "unit" | "function", "registration")
            | ("MAY_CALL", "function", "function")
    )
}

#[derive(Clone)]
pub struct Evidence<'a> {
    pub file: &'a str,
    pub source: &'a str,
    pub page: Option<&'a str>,
    pub locator: Locator,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn endpoint_contract() {
        let rules = [
            ("LOADS", "page", "unit"),
            ("PARENT_OF", "element", "element"),
            ("DEFINES", "unit", "function"),
            ("SELECTS", "function", "element"),
            ("HAS_LISTENER", "document", "registration"),
            ("HANDLED_BY", "registration", "function"),
            ("REGISTERS", "unit", "registration"),
            ("CALLS", "function", "function"),
            ("PASSES_FUNCTION", "function", "function"),
            ("MAY_CALL", "function", "function"),
        ];
        for (relation, from, to) in rules {
            assert!(valid_endpoints(relation, from, to));
            assert!(!valid_endpoints(relation, from, "page"));
        }
        assert!(!valid_endpoints("MAY_CALL", "unit", "function"));
        assert!(!valid_endpoints("CALLS", "element", "function"));
    }
}
