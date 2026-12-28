use super::{Coverage, Index};
use crate::{
    graph::{Graph, Locator},
    source::{DENIED, Result, Workspace},
};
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
const FORWARD: Records = TableDefinition::new("forward");
const REVERSE: Records = TableDefinition::new("reverse");
const DIAGNOSTICS: Records = TableDefinition::new("diagnostics");
const LOOKUP: Records = TableDefinition::new("lookup");
const EVIDENCE: Records = TableDefinition::new("evidence");
const DEPENDENTS: Records = TableDefinition::new("dependents");
const FAILED: &str = "INDEX_IO";
const INVALID: &str = "INVALID_INDEX";
const SCHEMA: u32 = 1;
const ANALYZER: &str = env!("CARGO_PKG_VERSION");

#[derive(Serialize, Deserialize)]
struct Manifest {
    schema: u32,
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

fn rows<T: DeserializeOwned>(tx: &ReadTransaction, table: Records) -> Result<BTreeMap<String, T>> {
    let records = tx.open_table(table).map_err(|_| INVALID)?;
    records
        .iter()
        .map_err(|_| FAILED)?
        .map(|item| {
            let (key, data) = item.map_err(|_| FAILED)?;
            let decoded = serde_json::from_slice(data.value()).map_err(|_| INVALID)?;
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
        let encoded = serde_json::to_vec(&value).map_err(|_| INVALID)?;
        target
            .insert(key.as_ref(), encoded.as_slice())
            .map_err(|_| FAILED)?;
    }
    Ok(())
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
        let m: Manifest = serde_json::from_slice(bytes.value()).map_err(|_| INVALID)?;
        if m.schema != SCHEMA || m.analyzer != ANALYZER || m.workspace != self.workspace {
            return Err("SCHEMA_MISMATCH");
        }
        let graph = Graph {
            nodes: rows(&tx, NODES)?,
            edges: rows(&tx, EDGES)?.into_values().collect(),
            outgoing: rows(&tx, FORWARD)?,
            incoming: rows(&tx, REVERSE)?,
            diagnostics: rows(&tx, DIAGNOSTICS)?.into_values().collect(),
        };
        graph.validate()?;
        for (outgoing, adjacency) in [(true, &graph.outgoing), (false, &graph.incoming)] {
            let mut count = 0;
            for (key, indices) in adjacency {
                for &i in indices {
                    let edge = graph.edges.get(i).ok_or(INVALID)?;
                    if key != if outgoing { &edge.from } else { &edge.to } {
                        return Err(INVALID);
                    }
                    count += 1;
                }
            }
            if count != graph.edges.len() {
                return Err(INVALID);
            }
        }
        Ok(Some(Index {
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
        }))
    }

    pub fn publish(
        &self,
        root: &Workspace,
        index: &Index,
        cancelled: impl Fn() -> bool,
    ) -> Result<()> {
        if self.workspace != root.id {
            return Err(DENIED);
        }
        index.graph.validate()?;
        let tx = self.database.begin_write().map_err(|_| FAILED)?;
        let graph = &index.graph;
        replace(&tx, FILES, &index.hashes, &cancelled)?;
        replace(&tx, JS, &index.units, &cancelled)?;
        replace(&tx, NODES, &graph.nodes, &cancelled)?;
        replace(
            &tx,
            EDGES,
            graph
                .edges
                .iter()
                .enumerate()
                .map(|(i, e)| (format!("{i:016x}"), e)),
            &cancelled,
        )?;
        replace(&tx, FORWARD, &graph.outgoing, &cancelled)?;
        replace(&tx, REVERSE, &graph.incoming, &cancelled)?;
        replace(
            &tx,
            DIAGNOSTICS,
            graph
                .diagnostics
                .iter()
                .enumerate()
                .map(|(i, d)| (format!("{i:016x}"), d)),
            &cancelled,
        )?;
        replace(
            &tx,
            EVIDENCE,
            graph
                .edges
                .iter()
                .enumerate()
                .map(|(i, e)| (&e.evidence_id, i)),
            &cancelled,
        )?;
        replace(&tx, DEPENDENTS, &index.dependents, &cancelled)?;
        replace(&tx, REPORTS, &index.reports, &cancelled)?;
        replace(
            &tx,
            LOOKUP,
            graph.nodes.values().flat_map(|node| {
                let mut keys = vec![(
                    format!("label/{}/{}", node.label.to_lowercase(), node.node_id),
                    &node.node_id,
                )];
                if let Locator::Structural { tag, id, .. } = &node.locator {
                    keys.push((format!("tag/{tag}/{}", node.node_id), &node.node_id));
                    if let Some(name) = id {
                        keys.push((format!("id/{name}/{}", node.node_id), &node.node_id));
                    }
                }
                keys
            }),
            &cancelled,
        )?;
        let manifest = Manifest {
            schema: SCHEMA,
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
        for (file, spans) in ranges {
            if cancelled() {
                return Err("CANCELLED");
            }
            let snap = index.verified_checked(root, file, &cancelled)?;
            for [a, b] in spans {
                if snap.text.get(a as usize..b as usize).is_none() {
                    return Err(INVALID);
                }
            }
        }
        if cancelled() {
            return Err("CANCELLED");
        }
        tx.commit().map_err(|_| FAILED)
    }
}
#[cfg(test)]
mod tests;
