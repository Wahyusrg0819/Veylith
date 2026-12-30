//! Derived label postings and bounded source searches over verified snapshots.
use crate::{
    context::Page,
    graph::{Graph, Node, id},
    source::{Result, Workspace},
    storage::Index,
};
use grep_matcher::Matcher;
use grep_regex::{RegexMatcher, RegexMatcherBuilder};
use grep_searcher::{Searcher, SearcherBuilder, Sink, SinkMatch};
use rayon::prelude::*;
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::{AtomicUsize, Ordering};

// Store each ID once. Postings contain positions in sorted node-ID order.
#[derive(Clone, Default)]
pub struct Lookup {
    ids: Vec<String>,
    symbols: HashMap<String, Vec<u32>>,
    grams: Option<HashMap<[u8; 3], Vec<u32>>>,
}

impl Lookup {
    pub fn has_symbol(&self, name: &str) -> bool {
        self.symbols.contains_key(name)
    }
    pub fn node<'a>(&self, graph: &'a Graph, pos: u32) -> &'a Node {
        &graph.nodes[&self.ids[pos as usize]]
    }

    pub fn build(graph: &Graph) -> Self {
        let mut lookup = Self {
            grams: Some(HashMap::new()),
            ..Self::default()
        };
        let mut budget = 2_000_000usize;
        for (i, n) in graph.nodes.values().enumerate() {
            lookup.ids.push(n.node_id.clone());
            if n.kind == "function" {
                lookup
                    .symbols
                    .entry(n.label.clone())
                    .or_default()
                    .push(i as u32);
            }
            if let Some(grams) = &mut lookup.grams {
                let lower = n.label.to_lowercase();
                if budget < lower.len() {
                    // Fall back to scanning labels for large graphs, never lose results.
                    lookup.grams = None;
                    continue;
                }
                budget -= lower.len();
                for key in lower.as_bytes().array_windows::<3>() {
                    let posting = grams.entry(*key).or_default();
                    if posting.last().copied() != Some(i as u32) {
                        posting.push(i as u32);
                    }
                }
            }
        }
        lookup
    }

    pub fn candidates<'a>(
        &'a self,
        graph: &'a Graph,
        kind: &str,
        query: &str,
        lower: &str,
    ) -> Box<dyn Iterator<Item = &'a Node> + 'a> {
        let hits = match kind {
            "symbol" | "function" => self.symbols.get(query),
            "text" if lower.len() >= 3 && self.grams.is_some() => {
                let grams = self.grams.as_ref().unwrap();
                // The rarest mandatory trigram is sufficient for an exact post-filter.
                lower
                    .as_bytes()
                    .array_windows::<3>()
                    .map(|g| grams.get(g))
                    .min_by_key(|v| v.map_or(0, Vec::len))
                    .flatten()
            }
            _ => return Box::new(graph.nodes.values()),
        };
        Box::new(
            hits.into_iter()
                .flatten()
                .map(|&i| &graph.nodes[&self.ids[i as usize]]),
        )
    }
}

const MATCH_LIMIT: usize = 100_000;

struct Hits<'a> {
    matcher: &'a RegexMatcher,
    count: &'a AtomicUsize,
    ranges: Vec<[u32; 2]>,
}

impl Sink for Hits<'_> {
    type Error = std::io::Error;
    fn matched(&mut self, _: &Searcher, line: &SinkMatch<'_>) -> std::io::Result<bool> {
        let bytes = line.bytes().strip_suffix(b"\n").unwrap_or(line.bytes());
        let base = line.absolute_byte_offset() as u32;
        self.matcher
            .find_iter(bytes, |m| {
                if m.is_empty() {
                    return true;
                }
                if self.count.fetch_add(1, Ordering::Relaxed) >= MATCH_LIMIT {
                    return false;
                }
                self.ranges
                    .push([base + m.start() as u32, base + m.end() as u32]);
                true
            })
            .map_err(std::io::Error::other)?;
        Ok(self.count.load(Ordering::Relaxed) <= MATCH_LIMIT)
    }
}

impl Index {
    pub fn grep(
        &self,
        root: &Workspace,
        kind: &str,
        query: &str,
        page: Option<&str>,
        loaded: &BTreeSet<&str>,
        window: &Page,
    ) -> Result<Value> {
        let matcher = RegexMatcherBuilder::new()
            .fixed_strings(kind == "literal")
            .size_limit(1 << 20)
            .dfa_size_limit(2 << 20)
            .line_terminator(Some(b'\n'))
            .build(query)
            .map_err(|_| "INVALID_REGEX")?;
        let jobs: Vec<_> = self
            .hashes
            .iter()
            .filter_map(|(file, hash)| {
                if crate::source::build_report(file) {
                    return None;
                }
                let source = id(&[file, hash]);
                if !self.graph.nodes.contains_key(&source)
                    || page.is_some_and(|p| p != source && !loaded.contains(source.as_str()))
                {
                    return None;
                }
                Some((file, source))
            })
            .collect();
        let count = AtomicUsize::new(0);
        let scan = |(file, _): &(&String, String)| {
            if count.load(Ordering::Relaxed) > MATCH_LIMIT {
                return Err("LIMIT_EXCEEDED");
            }
            let mut hits = Hits {
                matcher: &matcher,
                count: &count,
                ranges: vec![],
            };
            let snapshot = self.verified(root, file)?;
            SearcherBuilder::new()
                .bom_sniffing(false)
                .line_number(false)
                .build()
                .search_slice(&matcher, snapshot.text.as_bytes(), &mut hits)
                .map_err(|_| "SEARCH_FAILED")?;
            Ok(hits.ranges)
        };
        // Indexed parallel iterators keep the order of the input even on completion races.
        let ranges: Result<Vec<_>> = match &*crate::storage::WORKERS {
            Some(pool) if jobs.len() > 1 => pool.install(|| jobs.par_iter().map(scan).collect()),
            _ => jobs.iter().map(scan).collect(),
        };
        let ranges = ranges?;
        let total = count.into_inner();
        if total > MATCH_LIMIT {
            return Err("LIMIT_EXCEEDED");
        }
        if window.offset > 0 && window.offset >= total {
            return Err("INVALID_CURSOR");
        }
        let matches: Vec<_> = jobs
            .iter()
            .zip(ranges)
            .flat_map(|((file, source), ranges)| {
                ranges
                    .into_iter()
                    .map(move |[start, end]| (file, source, start, end))
            })
            .skip(window.offset)
            .take(window.limit)
            .map(|(file, source, start, end)| {
                json!({"file":file,"node_id":source,"kind":"source_match",
                "locator":{"kind":"byte_range","start":start,"end":end},
                "evidence_id":id(&[source,"source_match",&start.to_string(),&end.to_string()])})
            })
            .collect();
        Ok(json!({"matches":matches,"total":total}))
    }
}
