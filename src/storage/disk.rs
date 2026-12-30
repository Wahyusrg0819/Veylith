use super::{Coverage, Index};
use crate::{
    graph::{Graph, Locator},
    source::{DENIED, Result, Workspace},
};
use rayon::prelude::*;
use redb::{
    Database, DatabaseError, ReadTransaction, ReadableDatabase, ReadableTable, TableDefinition,
    TableError, WriteTransaction,
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{collections::BTreeMap, fs, path::Path};

type Records = TableDefinition<'static, &'static str, &'static [u8]>;
const META: Records = TableDefinition::new("manifest");
const FILES: Records = TableDefinition::new("files");
const REPORTS: Records = TableDefinition::new("reports");
const JS: Records = TableDefinition::new("js_units");
const NODES: Records = TableDefinition::new("nodes");
const EDGES: Records = TableDefinition::new("edges");
const DIAGNOSTICS: Records = TableDefinition::new("diagnostics");
const DEPENDENTS: Records = TableDefinition::new("dependents");
const FAILED: &str = "INDEX_IO";
const INVALID: &str = "INVALID_INDEX";
const SCHEMA: u32 = 2;
const ANALYZER: &str = env!("CARGO_PKG_VERSION");

#[derive(Serialize, Deserialize)]
struct Manifest {
    schema: u32,
    #[serde(default)]
    history: Vec<super::Revision>,
    analyzer: String,
    workspace: String,
    revision: String,
    scope: Option<Vec<String>>,
    mappings: Vec<((String, String), String)>,
    coverage: Coverage,
}

pub struct Store {
    database: Database,
    workspace: String,
}

fn decode<T: DeserializeOwned>(raw: &[u8]) -> Result<T> {
    let unpacked;
    let bytes = if let Some(compressed) = raw.strip_prefix(&[0]) {
        let size = u32::from_le_bytes(
            compressed
                .get(..4)
                .ok_or(INVALID)?
                .try_into()
                .map_err(|_| INVALID)?,
        );
        if size > 32 << 20 {
            return Err(INVALID);
        }
        unpacked = lz4_flex::block::decompress_size_prepended(compressed).map_err(|_| INVALID)?;
        unpacked.as_slice()
    } else {
        raw
    };
    serde_json::from_slice(bytes).map_err(|_| INVALID)
}

fn rows<T: DeserializeOwned>(tx: &ReadTransaction, table: Records) -> Result<BTreeMap<String, T>> {
    let records = tx.open_table(table).map_err(|_| INVALID)?;
    records
        .iter()
        .map_err(|_| FAILED)?
        .map(|item| {
            let (key, data) = item.map_err(|_| FAILED)?;
            let decoded = decode(data.value())?;
            Ok((key.value().to_owned(), decoded))
        })
        .collect()
}

fn replace<K: AsRef<str>, T: Serialize>(
    tx: &WriteTransaction,
    table: Records,
    items: impl IntoIterator<Item = (K, T)>,
    cancelled: &impl Fn() -> bool,
) -> Result<()> {
    tx.delete_table(table).map_err(|_| FAILED)?;
    let mut target = tx.open_table(table).map_err(|_| FAILED)?;
    for (key, value) in items {
        if cancelled() {
            return Err("CANCELLED");
        }
        let mut encoded = serde_json::to_vec(&value).map_err(|_| INVALID)?;
        if (1024..=32 << 20).contains(&encoded.len()) {
            let packed = lz4_flex::block::compress_prepend_size(&encoded);
            if packed.len() + 1 < encoded.len() {
                encoded.clear();
                encoded.push(0);
                encoded.extend_from_slice(&packed);
            }
        }
        target
            .insert(key.as_ref(), encoded.as_slice())
            .map_err(|_| FAILED)?;
    }
    Ok(())
}

fn blocks<T>(items: &[T]) -> impl Iterator<Item = (String, &[T])> {
    items
        .chunks(128)
        .enumerate()
        .map(|(i, data)| (format!("{i:016x}"), data))
}

impl Store {
    pub fn open(root: &Workspace, base: &Path) -> Result<Self> {
        let parent = Workspace::open(base)?;
        if parent.canonical.starts_with(&root.canonical) {
            return Err(DENIED);
        }
        let mut dir = base.to_path_buf();
        for part in ["Veylith", "indexes", &root.id] {
            dir.push(part);
            if !dir.try_exists().map_err(|_| FAILED)? {
                fs::create_dir(&dir).map_err(|_| FAILED)?;
            }
            let location = Workspace::open(&dir)?;
            if !location.canonical.starts_with(&parent.canonical)
                || location.canonical.starts_with(&root.canonical)
            {
                return Err(DENIED);
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).map_err(|_| FAILED)?;
            }
        }
        #[cfg(windows)]
        crate::windows::owner_only(&dir)?;
        let path = dir.join(format!("v{SCHEMA}.redb"));
        if let Ok(meta) = path.symlink_metadata()
            && (!meta.is_file() || meta.is_symlink())
        {
            return Err(DENIED);
        }
        let database = Database::builder()
            .set_cache_size(4 * 1024 * 1024)
            .create(path)
            .map_err(|e| match e {
                DatabaseError::DatabaseAlreadyOpen => "WORKSPACE_BUSY",
                _ => FAILED,
            })?;
        Ok(Self {
            database,
            workspace: root.id.clone(),
        })
    }

    pub fn load(&self) -> Result<Option<Index>> {
        let tx = self.database.begin_read().map_err(|_| FAILED)?;
        let meta = match tx.open_table(META) {
            Ok(table) => table,
            Err(TableError::TableDoesNotExist(_)) => return Ok(None),
            Err(_) => return Err(FAILED),
        };
        let bytes = meta.get("published").map_err(|_| FAILED)?.ok_or(INVALID)?;
        let m: Manifest = decode(bytes.value())?;
        if m.schema != SCHEMA
            || !(m.analyzer == ANALYZER || m.analyzer == "0.2.0")
            || m.workspace != self.workspace
        {
            return Err("SCHEMA_MISMATCH");
        }
        let mut graph = Graph::default();
        for nodes in rows::<Vec<crate::graph::Node>>(&tx, NODES)?.into_values() {
            for node in nodes {
                if graph.nodes.insert(node.node_id.clone(), node).is_some() {
                    return Err(INVALID);
                }
            }
        }
        for edges in rows::<Vec<crate::graph::Edge>>(&tx, EDGES)?.into_values() {
            for edge in edges {
                graph.push_edge(edge);
            }
        }
        graph.diagnostics = rows::<Vec<crate::graph::Diagnostic>>(&tx, DIAGNOSTICS)?
            .into_values()
            .flatten()
            .collect();
        graph.validate()?;
        Ok(Some(Index {
            lookup: crate::search::Lookup::build(&graph),
            graph,
            hashes: rows(&tx, FILES)?,
            units: rows(&tx, JS)?,
            dependents: rows(&tx, DEPENDENTS)?,
            reports: rows(&tx, REPORTS)?,
            recalculated: Vec::new(),
            scope: m.scope,
            mappings: m.mappings.into_iter().collect(),
            revision: m.revision,
            coverage: m.coverage,
            history: m.history,
            ..Index::default()
        }))
    }

    pub fn publish(
        &self,
        root: &Workspace,
        index: &Index,
        cancelled: impl Fn() -> bool + Sync,
    ) -> Result<()> {
        if self.workspace != root.id {
            return Err(DENIED);
        }
        index.graph.validate()?;
        let tx = self.database.begin_write().map_err(|_| FAILED)?;
        let graph = &index.graph;
        replace(&tx, FILES, &index.hashes, &cancelled)?;
        replace(&tx, JS, &index.units, &cancelled)?;
        // Store facts once. Rebuild adjacency and label postings from the same snapshot.
        let nodes: Vec<_> = graph.nodes.values().collect();
        replace(&tx, NODES, blocks(&nodes), &cancelled)?;
        replace(&tx, EDGES, blocks(&graph.edges), &cancelled)?;
        replace(&tx, DIAGNOSTICS, blocks(&graph.diagnostics), &cancelled)?;
        replace(&tx, DEPENDENTS, &index.dependents, &cancelled)?;
        replace(&tx, REPORTS, &index.reports, &cancelled)?;
        let manifest = Manifest {
            schema: SCHEMA,
            history: index.history.clone(),
            analyzer: ANALYZER.into(),
            workspace: self.workspace.clone(),
            revision: index.revision.clone(),
            coverage: index.coverage.clone(),
            scope: index.scope.clone(),
            mappings: index
                .mappings
                .iter()
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect(),
        };
        replace(&tx, META, [("published", manifest)], &cancelled)?;
        let mut ranges: BTreeMap<&str, Vec<[u32; 2]>> =
            index.hashes.keys().map(|p| (p.as_str(), vec![])).collect();
        for (path, locator) in graph
            .nodes
            .values()
            .map(|n| (&n.file, &n.locator))
            .chain(graph.edges.iter().map(|e| (&e.file, &e.locator)))
            .chain(graph.diagnostics.iter().map(|d| (&d.file, &d.locator)))
        {
            let file = ranges.get_mut(path.as_str()).ok_or(INVALID)?;
            if let Locator::ByteRange { start, end } = locator {
                file.push([*start, *end]);
            }
        }
        for edge in &graph.edges {
            let file = ranges.get_mut(edge.file.as_str()).ok_or(INVALID)?;
            file.extend(edge.guards.iter().map(|g| g.span));
        }
        let verify = |(file, spans): (&str, Vec<[u32; 2]>)| {
            if cancelled() {
                return Err("CANCELLED");
            }
            let snap = index.verified_checked(root, file, &cancelled)?;
            for [a, b] in spans {
                if snap.text.get(a as usize..b as usize).is_none() {
                    return Err(INVALID);
                }
            }
            Ok(())
        };
        if let Some(pool) = &*super::WORKERS
            && ranges.len() > 1
        {
            pool.install(|| ranges.into_par_iter().try_for_each(verify))?;
        } else {
            ranges.into_iter().try_for_each(verify)?;
        }
        if cancelled() {
            return Err("CANCELLED");
        }
        tx.commit().map_err(|_| FAILED)
    }
}
#[cfg(test)]
mod tests;
