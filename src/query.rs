use crate::{graph::Graph, source::Result};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

pub struct Query<'q> {
    pub node: &'q str,
    pub direction: &'q str,
    pub page: Option<&'q str>,
    pub event: Option<&'q str>,
    pub types: Option<&'q [String]>,
    pub depth: usize,
    pub max_nodes: usize,
    pub timeout_ms: u64,
}

#[derive(Clone, PartialEq, Eq)]
struct Visit<'a> {
    node: &'a str,
    page: Option<&'a str>,
    supplier: Option<&'a str>,
}

struct Path<'a> {
    current: Visit<'a>,
    parents: Vec<Visit<'a>>,
    evidence: Vec<&'a str>,
    depth: usize,
    ancestor: bool,
}

impl Graph {
    pub fn relationships(&self, query: Query<'_>) -> Result<Value> {
        let start = Instant::now();
        if query.depth > 8
            || !(1..=500).contains(&query.max_nodes)
            || !(1..=3000).contains(&query.timeout_ms)
        {
            return Err("LIMIT_EXCEEDED");
        }
        let timeout = Duration::from_millis(query.timeout_ms);
        let incoming = match query.direction {
            "outgoing" => false,
            "incoming" => true,
            _ => return Err("INVALID_DIRECTION"),
        };
        let target = self.nodes.get(query.node).ok_or("NODE_NOT_FOUND")?;
        if let (Some(expected), Some(actual)) = (query.page, target.page_id.as_deref())
            && expected != actual
        {
            return Err("NODE_NOT_FOUND");
        }
        let page = query.page.or(target.page_id.as_deref());
        let mut queue = VecDeque::new();
        let mut result = Vec::new();
        let mut truncated = false;
        let mut visited = 0;
        let mut push_start = |node_id, ancestor: bool| {
            if queue.len() >= query.max_nodes {
                truncated = true;
                return;
            }
            queue.push_back(Path {
                current: Visit {
                    node: node_id,
                    page,
                    supplier: None,
                },
                parents: vec![],
                evidence: vec![],
                depth: 0,
                ancestor,
            });
        };
        push_start(target.node_id.as_str(), false);
        if target.kind == "element" && query.event.is_some() && !incoming {
            let mut parent = target.parent_id.as_ref();
            let mut hops = 0;
            while let Some(node) = parent.and_then(|id| self.nodes.get(id)) {
                if hops >= query.max_nodes {
                    break;
                }
                if node.kind == "element" {
                    push_start(node.node_id.as_str(), true);
                }
                hops += 1;
                parent = node.parent_id.as_ref();
            }
            if let Some(doc) = self
                .nodes
                .values()
                .find(|node| node.kind == "document" && node.page_id.as_deref() == page)
            {
                push_start(doc.node_id.as_str(), true);
            }
        }
        let adjacency = if incoming {
            &self.incoming
        } else {
            &self.outgoing
        };
        'walk: while let Some(path) = queue.pop_front() {
            if visited >= query.max_nodes || start.elapsed() >= timeout {
                truncated = true;
                break;
            }
            visited += 1;
            let current = &path.current;
            for &i in adjacency.get(current.node).into_iter().flatten() {
                if start.elapsed() >= timeout || result.len() >= query.max_nodes {
                    truncated = true;
                    break 'walk;
                }
                let edge = &self.edges[i];
                let included = if let Some(types) = query.types {
                    types.contains(&edge.relation)
                } else {
                    matches!(
                        edge.relation.as_str(),
                        "CALLS"
                            | "MAY_CALL"
                            | "HAS_LISTENER"
                            | "HANDLED_BY"
                            | "IMPORTS"
                            | "DYNAMIC_IMPORT"
                            | "CHUNK_CHILD"
                            | "ROUTE_CHUNK"
                            | "ROUTE_COMPONENT"
                            | "LAZY_CHUNK"
                    )
                };
                if !included {
                    continue;
                }
                if let (Some(page), Some(on)) = (current.page, edge.page_id.as_deref())
                    && page != on
                {
                    continue;
                }
                if let Some(event) = query.event
                    && [edge.from.as_str(), edge.to.as_str()].iter().any(|id| {
                        self.nodes
                            .get(*id)
                            .is_some_and(|n| n.kind == "registration" && n.label != event)
                    })
                {
                    continue;
                }
                if let Some(site) = current.supplier {
                    if incoming
                        && edge.relation == "CALLS"
                        && edge.call_site.as_deref() != Some(site)
                    {
                        continue;
                    }
                    if !incoming
                        && edge.relation == "MAY_CALL"
                        && edge.via_call_site.as_deref() != Some(site)
                    {
                        continue;
                    }
                }
                let target_id = if incoming { &edge.from } else { &edge.to };
                let dest = self.nodes.get(target_id).ok_or("INVALID_GRAPH")?;
                let cost = usize::from(matches!(
                    edge.relation.as_str(),
                    "CALLS"
                        | "MAY_CALL"
                        | "IMPORTS"
                        | "DYNAMIC_IMPORT"
                        | "CHUNK_CHILD"
                        | "ROUTE_CHUNK"
                        | "ROUTE_COMPONENT"
                        | "LAZY_CHUNK"
                ));
                let depth = path.depth + cost;
                if depth > query.depth {
                    truncated = true;
                    continue;
                }
                let next = Visit {
                    node: target_id,
                    page: current.page.or(edge.page_id.as_deref()),
                    supplier: if incoming {
                        edge.via_call_site.as_deref()
                    } else {
                        edge.call_site.as_deref()
                    },
                };
                let cycle = path.parents.contains(&next) || next == *current;
                let mut evidence = path.evidence.clone();
                evidence.push(&edge.evidence_id);
                let mut shown = json!(edge);
                shown["confidence"] = json!(crate::insights::confidence(edge));
                if path.ancestor && edge.relation == "HAS_LISTENER" {
                    shown["position"] = json!("ancestor");
                }
                result.push(json!({"node_id":target_id,"label":dest.label,"file":dest.file,"depth":depth,
                    "path":evidence,"edge":shown,"cycle":cycle,"propagation_candidate":path.ancestor}));
                if cycle {
                    truncated = true;
                    continue;
                }
                if visited + queue.len() >= query.max_nodes {
                    truncated = true;
                    continue;
                }
                let mut parents = path.parents.clone();
                parents.push(current.clone());
                queue.push_back(Path {
                    current: next,
                    parents,
                    evidence,
                    depth,
                    ancestor: path.ancestor,
                });
            }
        }
        Ok(json!({"paths":result,"visited":visited,"more_evidence":truncated}))
    }
}
