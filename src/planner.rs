//! Query planning and an offline sparse concept embedding over indexed metadata.
//! Tokens share a dimension for common English and Indonesian UI concepts.
//! The embedding never contains source snippets, and is rebuilt per revision.
use crate::{
    context::Page,
    graph::Graph,
    source::{Result, Workspace},
    storage::Index,
};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};

#[derive(Default, Clone)]
pub struct Embeddings {
    postings: HashMap<String, Vec<(u32, f32)>>,
    size: usize,
}

fn concept(word: &str) -> &str {
    match word {
        "simpan" | "menyimpan" | "saves" | "saving" | "saved" | "store" | "persist" | "commit" => {
            "save"
        }
        "batal" | "batalkan" | "abort" | "dismiss" => "cancel",
        "profil" | "biodata" => "profile",
        "konfirmasi" | "confirmation" | "confirming" | "acknowledge" => "confirm",
        "tampilkan" | "menampilkan" | "render" | "display" | "view" => "show",
        "tombol" | "btn" | "buttons" => "button",
        "fungsi" | "functions" | "handler" | "callback" | "method" => "function",
        "listeners" | "listener" | "event" | "registration" => "listener",
        "klik" | "clicked" | "onclick" => "click",
        "pencarian" | "cari" | "temukan" | "find" | "lookup" | "query" => "search",
        "halaman" | "screen" => "page",
        "kirim" | "submit" | "send" => "send",
        "muat" | "fetch" | "retrieve" | "read" | "get" => "load",
        "tambah" | "add" | "new" => "create",
        "ubah" | "edit" | "change" => "update",
        "hapus" | "remove" | "destroy" => "delete",
        "daftar" | "items" | "collection" => "list",
        "bundle" | "chunks" => "chunk",
        "komponen" => "component",
        "rute" => "route",
        "berkas" => "file",
        "validasi" | "validation" | "verify" => "validate",
        "pengguna" | "users" => "user",
        "kembali" | "return" => "back",
        "on" | "a" | "an" | "the" | "and" | "of" | "for" | "to" | "yang" | "dan" | "di"
        | "untuk" => "",
        _ => word,
    }
}

fn tokens(text: &str) -> impl Iterator<Item = String> {
    let mut words = String::new();
    let mut lower = false;
    for c in text.chars() {
        if !c.is_alphanumeric() || lower && c.is_uppercase() {
            words.push(' ');
        }
        if c.is_alphanumeric() {
            words.extend(c.to_lowercase());
        }
        lower = c.is_lowercase();
    }
    let unique: BTreeSet<_> = words
        .split_whitespace()
        .map(concept)
        .filter(|w| !w.is_empty())
        .map(str::to_owned)
        .collect();
    unique.into_iter()
}

impl Embeddings {
    pub fn build(graph: &Graph) -> Result<Self> {
        let mut out = Self {
            size: graph.nodes.len(),
            ..Self::default()
        };
        let mut budget = 2_000_000usize;
        for (pos, n) in graph.nodes.values().enumerate() {
            let mut weights = BTreeMap::<String, f32>::new();
            let mut add = |text: &str, weight: f32| {
                for token in tokens(text).take(48) {
                    let w = weights.entry(token).or_default();
                    *w = w.max(weight);
                }
            };
            add(&n.label, 1.0);
            add(&n.kind, 0.65);
            if let crate::graph::Locator::Structural { tag, id, .. } = &n.locator {
                add(tag, 0.7);
                if let Some(id) = id {
                    add(id, 0.9);
                }
            }
            // A low-weight neighbor feature disambiguates otherwise anonymous handlers.
            for &edge in graph.incoming.get(&n.node_id).into_iter().flatten().take(4) {
                let e = &graph.edges[edge];
                if matches!(e.relation.as_str(), "HANDLED_BY" | "HAS_LISTENER" | "CALLS") {
                    add(&graph.nodes[&e.from].label, 0.22);
                }
            }
            let norm = weights
                .values()
                .map(|w| w * w)
                .sum::<f32>()
                .sqrt()
                .max(0.001);
            for (token, w) in weights {
                budget = budget
                    .checked_sub(1 + token.len() / 8)
                    .ok_or("LIMIT_EXCEEDED")?;
                out.postings
                    .entry(token)
                    .or_default()
                    .push((pos as u32, w / norm));
            }
        }
        Ok(out)
    }

    pub fn rank(&self, query: &str) -> HashMap<u32, f32> {
        let mut scores = HashMap::new();
        let mut norm = 0.0;
        for t in tokens(query) {
            if let Some(posting) = self.postings.get(&t) {
                let idf = 1.0 + ((1 + self.size) as f32 / (1 + posting.len()) as f32).ln();
                norm += idf * idf;
                for &(pos, weight) in posting {
                    *scores.entry(pos).or_insert(0.0) += weight * idf;
                }
            }
        }
        for score in scores.values_mut() {
            *score /= norm.sqrt();
        }
        scores
    }
}

impl Index {
    pub fn planned(
        &self,
        root: &Workspace,
        query: &str,
        page: Option<&str>,
        window: &Page,
    ) -> Result<Value> {
        let q = query.trim();
        let explicit = q.split_once(':').filter(|(k, _)| {
            matches!(
                *k,
                "chunk"
                    | "file"
                    | "function"
                    | "element"
                    | "symbol"
                    | "selector"
                    | "route"
                    | "component"
                    | "regex"
                    | "literal"
                    | "text"
                    | "semantic"
            )
        });
        let (kind, term) = if let Some((kind, term)) = explicit {
            (kind, term.trim())
        } else if q.starts_with(['#', '.', '[']) && !q.starts_with("./") && !q.starts_with("../") {
            ("selector", q)
        } else if let Some(inner) = q.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
            ("literal", inner)
        } else if q.contains('/') || crate::source::allowed(q) {
            ("file", q.strip_prefix("./").unwrap_or(q))
        } else if self.lookup.has_symbol(q) {
            ("function", q)
        } else if matches!(q, "chunks" | "routes" | "components") {
            (q.trim_end_matches('s'), "*")
        } else if q.contains(char::is_whitespace) {
            ("semantic", q)
        } else {
            ("text", q)
        };
        let probe;
        let first =
            if window.offset > 0 && explicit.is_none() && matches!(kind, "text" | "semantic") {
                probe = Page::new(root, self, "auto", query, page, 1, None)?;
                &probe
            } else {
                window
            };
        let mut selected = kind;
        let mut result = self.search_page(root, selected, term, page, first)?;
        if explicit.is_none() && result["total"] == 0 && matches!(kind, "text" | "semantic") {
            if kind == "text" {
                selected = "semantic";
                result = self.search_page(root, selected, term, page, first)?;
            }
            if result["total"] == 0 {
                selected = "literal";
                result = self.search_page(root, selected, term, page, window)?;
            }
        }
        if first.offset != window.offset && selected != "literal" {
            result = self.search_page(root, selected, term, page, window)?;
        }
        let engine = match selected {
            "semantic" => "local_concepts",
            "literal" | "regex" => "ripgrep",
            _ => "graph",
        };
        result["plan"] = json!({"engine":engine,"kind":selected,"fallback":selected!=kind});
        Ok(result)
    }
}
