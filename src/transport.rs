use crate::{
    context::{MAX_BYTES, envelope},
    source::{Result as DomainResult, Workspace},
    storage::{
        Index,
        coordinator::{Coordinator, Plan},
    },
};
use rmcp::{
    ErrorData, RoleServer, ServerHandler,
    handler::server::{router::tool::ToolRouter, wrapper::Parameters},
    model::{CallToolResult, ContentBlock, Implementation, ServerCapabilities, ServerConfig},
    schemars,
    service::RequestContext,
    tool, tool_handler, tool_router,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct StatusArgs {
    /// Optional health, history or doctor. These views never scan sources.
    view: Option<String>,
    job_id: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct IndexArgs {
    mode: Option<String>,
    /// Explicit files can also include supported build reports and JS source maps.
    files: Option<Vec<String>>,
    #[serde(default)]
    mappings: Option<Vec<Mapping>>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct Mapping {
    page: String,
    src: String,
    file: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct SearchArgs {
    /// auto (query planner), semantic (offline concepts), element, selector, function, symbol, text (label), file, chunk, route, component, literal or regex (source).
    #[serde(default = "auto_kind")]
    kind: String,
    query: String,
    page_id: Option<String>,
    /// Default 10, maximum 50. Keep parameters unchanged with a cursor.
    limit: Option<usize>,
    cursor: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct InspectArgs {
    node_id: String,
    revision: String,
    #[serde(default)]
    include_snippet: bool,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct RelationshipsArgs {
    node_id: String,
    revision: String,
    direction: String,
    page_id: Option<String>,
    event: Option<String>,
    types: Option<Vec<String>>,
    /// Function call or build dependency depth. Default 3, maximum 8.
    depth: Option<usize>,
    /// Default 100, maximum 500.
    max_nodes: Option<usize>,
    /// Default 1000, maximum 3000 milliseconds.
    timeout_ms: Option<u64>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct ContextArgs {
    node_id: String,
    revision: String,
    /// event_flow for elements, callers or explain_function for functions.
    intent: String,
    /// Event name, required for event_flow.
    event: Option<String>,
    page_id: Option<String>,
    /// Estimated application payload budget. Default 2000, maximum 8000.
    budget_tokens: Option<usize>,
    #[serde(default)]
    include_snippets: bool,
    /// Remove repeated path metadata, preserving evidence, guards and limitations.
    #[serde(default)]
    compact: bool,
}

fn auto_kind() -> String {
    "auto".into()
}

pub struct Server {
    root: Arc<Workspace>,
    pub coordinator: Arc<Coordinator>,
    tool_router: ToolRouter<Self>,
    // Only metadata, keyed by the revision-bound page cursor. Read after coordinator verification.
    pages: std::sync::Mutex<std::collections::VecDeque<(String, Value)>>,
}

type Response = Result<CallToolResult, ErrorData>;

impl Server {
    pub fn new(root: Workspace, base: &std::path::Path, manual: bool) -> DomainResult<Self> {
        let root = Arc::new(root);
        let coordinator = Coordinator::open(root.clone(), base, manual)?;
        Ok(Self {
            root,
            coordinator,
            tool_router: Self::tool_router(),
            pages: Default::default(),
        })
    }

    async fn failure(&self, code: &'static str) -> Response {
        let snapshot = self.coordinator.status(None).await.index;
        self.respond(snapshot.as_deref(), Err(code))
    }

    async fn check_target(
        &self,
        node: &str,
        revision: &str,
        page: Option<&str>,
        kind: Option<&str>,
    ) -> DomainResult<()> {
        let current = self.coordinator.status(None).await;
        let Some(snapshot) = current.index else {
            return Err(current.recovery.unwrap_or("NOT_INDEXED"));
        };
        if snapshot.revision != revision {
            return Err("STALE_REVISION");
        }
        let target = snapshot.graph.nodes.get(node).ok_or("NODE_NOT_FOUND")?;
        if kind.is_some_and(|k| k != target.kind) {
            return Err("INVALID_INTENT");
        }
        if let Some(id) = page
            && (snapshot
                .graph
                .nodes
                .get(id)
                .is_none_or(|p| p.kind != "page")
                || target.page_id.as_deref().is_some_and(|p| p != id))
        {
            return Err("NODE_NOT_FOUND");
        }
        Ok(())
    }

    fn respond(&self, index: Option<&Index>, result: DomainResult<Value>) -> Response {
        self.render(index, result, None, 2000)
    }

    fn render(
        &self,
        index: Option<&Index>,
        result: DomainResult<Value>,
        window: Option<&crate::context::Page>,
        budget: usize,
    ) -> Response {
        let mut body = match result {
            Ok(data) => envelope(&self.root, index, data),
            Err(code) => {
                let mut error = envelope(&self.root, index, json!({"code":code}));
                error["coverage"] = Value::Null;
                return Ok(CallToolResult::structured_error(error));
            }
        };
        let mut limited = false;
        let mut minimal = false;
        loop {
            if let Some(page) = window
                && let Some(items) = body["data"]["matches"].as_array()
            {
                let next = page.offset + items.len();
                if body["data"]["total"]
                    .as_u64()
                    .is_some_and(|n| next < n as usize)
                {
                    limited = true;
                    body["next_cursor"] = json!(page.cursor(next));
                }
            }
            if limited
                || body["data"]["snippet_truncated"] == true
                || body["data"]["more_evidence"] == true
            {
                body["truncated"] = json!(true);
                body["reason"] = json!("LIMIT_EXCEEDED");
            }
            let mut out = CallToolResult::structured(body.clone());
            if body["data"]["snippet"].is_string() || body["data"]["snippets"].is_array() {
                // Keep one snippet across both result representations.
                let mut metadata = body.clone();
                if let Some(data) = metadata["data"].as_object_mut() {
                    data.remove("snippet");
                    data.remove("snippets");
                }
                out.structured_content = Some(metadata);
            }
            let size = serde_json::to_vec(&out)
                .map_err(|_| ErrorData::internal_error("Serialization failed", None))?
                .len();
            let tokens = size.div_ceil(4);
            if size <= if budget > 2000 { 32768 } else { MAX_BYTES } && tokens <= budget {
                if body["estimated_tokens"] != tokens {
                    body["estimated_tokens"] = json!(tokens);
                    continue;
                }
                return Ok(out);
            }
            limited = true;
            if let Some(snips) = body["data"]
                .get_mut("snippets")
                .and_then(Value::as_array_mut)
                && !snips.is_empty()
            {
                snips.pop();
                continue;
            }
            if let Some(paths) = body["data"].get_mut("paths").and_then(Value::as_array_mut)
                && paths.len() > 1
            {
                let keep = paths.len().saturating_mul(budget) / tokens;
                paths.truncate(keep.clamp(1, paths.len() - 1));
                continue;
            }
            if let Some(items) = body["data"]
                .get_mut("matches")
                .and_then(Value::as_array_mut)
                && items.len() > 1
            {
                let keep = items.len().saturating_mul(budget) / tokens;
                items.truncate(keep.clamp(1, items.len() - 1));
                continue;
            }
            if let Some(edges) = body["data"].get_mut("edges").and_then(Value::as_array_mut)
                && edges.len() > 1
            {
                edges.pop();
                continue;
            }
            if body["coverage"]["issues"]
                .as_array()
                .is_some_and(|v| !v.is_empty())
            {
                body["coverage"]["issues"] = json!([]);
                continue;
            }
            if !minimal {
                minimal = true;
                if let Some(item) = body["data"]
                    .get_mut("matches")
                    .and_then(Value::as_array_mut)
                    .and_then(|a| a.first_mut())
                {
                    *item = json!({"node_id":item["node_id"],"kind":item["kind"],"omitted":"LIMIT_EXCEEDED"});
                } else {
                    let data = &body["data"];
                    let identity = data["node_id"]
                        .as_str()
                        .or_else(|| data["node"]["node_id"].as_str())
                        .or_else(|| data["paths"][0]["edge"]["from"].as_str());
                    body["data"] = json!({"node_id":identity,"omitted":"LIMIT_EXCEEDED","limitations":data["limitations"]});
                }
                continue;
            }
            return Ok(CallToolResult::error(vec![ContentBlock::text(
                "LIMIT_EXCEEDED",
            )]));
        }
    }
}

#[tool_router]
impl Server {
    #[tool(
        description = "Report the published revision and limits. Optional view health, history or doctor. No source scan."
    )]
    async fn status(&self, Parameters(args): Parameters<StatusArgs>) -> Response {
        let s = self.coordinator.status(args.job_id.as_deref()).await;
        if args.job_id.is_some() && s.job.is_none() {
            return self.respond(s.index.as_deref(), Err("JOB_NOT_FOUND"));
        }
        if let Some(view) = args.view.as_deref() {
            let result = match view {
                "history" => s
                    .index
                    .as_ref()
                    .map(|i| json!({"revisions":i.history}))
                    .ok_or("NOT_INDEXED"),
                "health" => s
                    .index
                    .as_deref()
                    .map(|index| index.health())
                    .ok_or("NOT_INDEXED"),
                "doctor" => Ok(
                    json!({"server_version":env!("CARGO_PKG_VERSION"),"state":s.state,
                    "recovery":s.recovery,"workspace_mode":self.root.follows_workspace,
                    "automatic_refresh":!self.coordinator.manual,"workers":crate::storage::WORKERS.is_some(),
                    "graph_valid":s.index.as_ref().map(|i|i.graph.validate().is_ok()),
                    "planner":["graph","ripgrep","local_concepts"]}),
                ),
                _ => Err("INVALID_VIEW"),
            };
            return self.respond(s.index.as_deref(), result);
        }
        self.respond(s.index.as_deref(),Ok(json!({"status":s.state,"server_version":env!("CARGO_PKG_VERSION"),
            "root_mode":if self.root.follows_workspace{"workspace"}else{"fixed"},
            "job":s.job,"indexing":s.running,"recovery":s.recovery,
            "update_mode":if self.coordinator.manual{"manual"}else{"on_demand"},
            "scope":s.index.as_ref().map(|i| if i.scope.is_some(){"files"}else{"workspace"}),
            "max_payload_bytes":MAX_BYTES,"max_budget_tokens":8000,"max_candidates":50,
            "max_depth":8,"max_nodes":500,"max_timeout_ms":3000,
            "max_file_bytes":crate::source::FILE_LIMIT,"max_workspace_bytes":crate::source::TOTAL_LIMIT})))
    }

    #[tool(
        description = "Index approved HTML, JS, TS, JSX, TSX and inline Vue/Svelte scripts. Explicit files may include Vite, Webpack, Rspack, esbuild, Rollup, Next.js or Parcel reports. Build metadata never grants access to referenced assets."
    )]
    async fn index_project(
        &self,
        Parameters(args): Parameters<IndexArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> Response {
        let rebuild = args.mode.as_deref() == Some("rebuild");
        if !matches!(args.mode.as_deref(), None | Some("incremental" | "rebuild"))
            || (rebuild && args.files.is_some())
        {
            return Err(ErrorData::invalid_params("Invalid mode or scope", None));
        }
        let mut mappings = None;
        if let Some(items) = args.mappings {
            let mut values = crate::storage::Mappings::new();
            for item in items {
                if values.insert((item.page, item.src), item.file).is_some() {
                    return Err(ErrorData::invalid_params("Duplicate script mapping", None));
                }
            }
            mappings = Some(values);
        }
        let plan = Plan {
            rebuild,
            files: args.files,
            mappings,
            check_only: false,
        };
        let progress = ctx.meta.get_progress_token();
        if let Some(token) = progress.clone() {
            let _ = ctx
                .peer
                .notify_progress(
                    rmcp::model::ProgressNotificationParam::new(token, 0.0)
                        .with_total(1.0)
                        .with_message("Checking sources"),
                )
                .await;
        }
        let token = ctx.ct.clone();
        let publication = match self
            .coordinator
            .run(Some(plan), move || token.is_cancelled())
            .await
        {
            Ok(v) => v,
            Err(code) => return self.failure(code).await,
        };
        if let Some(token) = progress {
            let _ = ctx
                .peer
                .notify_progress(
                    rmcp::model::ProgressNotificationParam::new(token, 1.0)
                        .with_total(1.0)
                        .with_message("Revision ready"),
                )
                .await;
        }
        let index = publication.index;
        let mut data = json!(publication.job);
        data["relinked_modules"] = json!(if publication.job.recalculated == 0 {
            0
        } else {
            index.relinked
        });
        data["reused_modules"] = json!(if publication.job.recalculated == 0 {
            index.units.len()
        } else {
            index.reused_links
        });
        data["processed"] = json!(index.coverage.processed);
        data["skipped"] = json!(index.coverage.skipped);
        data["failed"] = json!(index.coverage.failed);
        data["chunks"] = json!(
            index
                .graph
                .nodes
                .values()
                .filter(|n| n.kind == "chunk")
                .count()
        );
        data["chunk_links"] = json!(
            index
                .graph
                .edges
                .iter()
                .filter(|e| matches!(
                    e.relation.as_str(),
                    "IMPORTS" | "DYNAMIC_IMPORT" | "CHUNK_CHILD"
                ))
                .count()
        );
        self.respond(Some(&index), Ok(data))
    }

    #[tool(
        description = "Use auto to plan a query or semantic for local concept similarity. Find nodes by element, selector, function, symbol, text (label), file, chunk, route or component. Use * to list all chunks, routes or components. Use literal or regex to search indexed HTML/JS source for byte ranges, including minified files."
    )]
    async fn search(
        &self,
        Parameters(args): Parameters<SearchArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> Response {
        if !matches!(
            args.kind.as_str(),
            "auto"
                | "semantic"
                | "element"
                | "selector"
                | "function"
                | "symbol"
                | "text"
                | "file"
                | "chunk"
                | "literal"
                | "regex"
                | "route"
                | "component"
        ) {
            return self.failure("UNSUPPORTED_KIND").await;
        }
        if args.query.trim().is_empty()
            || args.query.len() > 512
            || !(1..=50).contains(&args.limit.unwrap_or(10))
        {
            return self.failure("LIMIT_EXCEEDED").await;
        }
        if args.kind == "selector" {
            if args.query.contains("::") {
                return self.failure("UNSUPPORTED_SELECTOR").await;
            }
            if scraper::Selector::parse(&args.query).is_err() {
                return self.failure("INVALID_SELECTOR").await;
            }
        }
        if args.cursor.is_some() || args.page_id.is_some() {
            let state = self.coordinator.status(None).await;
            if let Some(current) = state.index {
                if let Some(page) = &args.page_id
                    && current
                        .graph
                        .nodes
                        .get(page)
                        .is_none_or(|p| p.kind != "page")
                {
                    return self.failure("NODE_NOT_FOUND").await;
                }
                if let Err(code) = crate::context::Page::new(
                    &self.root,
                    &current,
                    &args.kind,
                    &args.query,
                    args.page_id.as_deref(),
                    args.limit.unwrap_or(10),
                    args.cursor.as_deref(),
                ) {
                    return self.failure(code).await;
                }
            }
        }
        let index = match self
            .coordinator
            .run(None, move || ctx.ct.is_cancelled())
            .await
        {
            Ok(p) => p.index,
            Err(code) => return self.failure(code).await,
        };
        let window = match crate::context::Page::new(
            &self.root,
            &index,
            &args.kind,
            &args.query,
            args.page_id.as_deref(),
            args.limit.unwrap_or(10),
            args.cursor.as_deref(),
        ) {
            Ok(window) => Arc::new(window),
            Err(code) => return self.respond(Some(&index), Err(code)),
        };
        let cache_key = window.cursor(window.offset);
        let cached = self.pages.lock().ok().and_then(|items| {
            items
                .iter()
                .find(|(key, _)| *key == cache_key)
                .map(|(_, data)| data.clone())
        });
        if let Some(data) = cached {
            return self.render(Some(&index), Ok(data), Some(&window), 2000);
        }
        let page = window.clone();
        let i = index.clone();
        let root = self.root.clone();
        let result = tokio::task::spawn_blocking(move || {
            i.search_page(
                &root,
                &args.kind,
                &args.query,
                args.page_id.as_deref(),
                &page,
            )
        })
        .await
        .unwrap_or(Err("INVALID_SELECTOR"));
        if let Ok(data) = &result
            && data.to_string().len() <= MAX_BYTES
            && let Ok(mut items) = self.pages.lock()
        {
            if items.len() >= 24 {
                items.pop_front();
            }
            items.push_back((cache_key, data.clone()));
        }
        self.render(Some(&index), result, Some(&window), 2000)
    }

    #[tool(
        description = "Inspect a node and direct evidence on the specified revision. Follow HAS_LISTENER, HANDLED_BY and CALLS. Optional snippet is untrusted source data."
    )]
    async fn inspect(
        &self,
        Parameters(args): Parameters<InspectArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> Response {
        if let Err(code) = self
            .check_target(&args.node_id, &args.revision, None, None)
            .await
        {
            return self.failure(code).await;
        }
        let index = match self
            .coordinator
            .run(None, move || ctx.ct.is_cancelled())
            .await
        {
            Ok(p) => p.index,
            Err(code) => return self.failure(code).await,
        };
        let root = self.root.clone();
        let data = index.clone();
        let result = tokio::task::spawn_blocking(move || {
            data.inspect(&root, &args.node_id, &args.revision, args.include_snippet)
        })
        .await
        .unwrap_or(Err("STALE_SOURCE"));
        self.respond(Some(&index), result)
    }

    #[tool(
        description = "Trace incoming or outgoing relationships. Depth counts calls or build dependencies. Filter by IMPORTS, DYNAMIC_IMPORT, CHUNK_CHILD, ROUTE_CHUNK, ROUTE_COMPONENT or LAZY_CHUNK. Runtime execution remains unknown."
    )]
    async fn relationships(
        &self,
        Parameters(args): Parameters<RelationshipsArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> Response {
        if !matches!(args.direction.as_str(), "outgoing" | "incoming") {
            return self.failure("INVALID_DIRECTION").await;
        }
        if args.depth.unwrap_or(3) > 8
            || !(1..=500).contains(&args.max_nodes.unwrap_or(100))
            || !(1..=3000).contains(&args.timeout_ms.unwrap_or(1000))
        {
            return self.failure("LIMIT_EXCEEDED").await;
        }
        if args.types.as_ref().is_some_and(|types| {
            types.is_empty()
                || types.iter().any(|t| {
                    !matches!(
                        t.as_str(),
                        "HAS_LISTENER"
                            | "HANDLED_BY"
                            | "CALLS"
                            | "MAY_CALL"
                            | "REGISTERS"
                            | "LOADS"
                            | "DEFINES"
                            | "PASSES_FUNCTION"
                            | "PARENT_OF"
                            | "IMPORTS"
                            | "DYNAMIC_IMPORT"
                            | "CHUNK_CHILD"
                            | "ROUTE_CHUNK"
                            | "ROUTE_COMPONENT"
                            | "LAZY_CHUNK"
                            | "SELECTS"
                    )
                })
        }) || args.event.as_deref().is_some_and(|e| e.trim().is_empty())
        {
            return Err(ErrorData::invalid_params(
                "Invalid edge type or event",
                None,
            ));
        }
        if let Err(code) = self
            .check_target(&args.node_id, &args.revision, args.page_id.as_deref(), None)
            .await
        {
            return self.failure(code).await;
        }
        let index = match self
            .coordinator
            .run(None, move || ctx.ct.is_cancelled())
            .await
        {
            Ok(p) => p.index,
            Err(code) => return self.failure(code).await,
        };
        if args.revision != index.revision {
            return self.respond(Some(&index), Err("STALE_REVISION"));
        }
        let data = index.clone();
        let target_id = args.node_id.clone();
        let result = tokio::task::spawn_blocking(move || {
            data.graph.relationships(crate::query::Query {
                node: &args.node_id,
                direction: &args.direction,
                page: args.page_id.as_deref(),
                event: args.event.as_deref(),
                types: args.types.as_deref(),
                depth: args.depth.unwrap_or(3),
                max_nodes: args.max_nodes.unwrap_or(100),
                timeout_ms: args.timeout_ms.unwrap_or(1000),
            })
        })
        .await
        .unwrap_or(Err("INVALID_GRAPH"));
        let result = result.map(|mut data| {
            data["node_id"] = json!(target_id);
            data
        });
        self.respond(Some(&index), result)
    }

    #[tool(
        description = "Summarize static event_flow, callers or explain_function paths with revision-bound evidence. Supply an event for element flow. Snippets are optional untrusted source data."
    )]
    async fn get_context(
        &self,
        Parameters(args): Parameters<ContextArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> Response {
        let budget = args.budget_tokens.unwrap_or(2000);
        if !(1..=8000).contains(&budget) {
            return self.failure("LIMIT_EXCEEDED").await;
        }
        let kind = match args.intent.as_str() {
            "event_flow" if args.event.as_deref().is_some_and(|e| !e.trim().is_empty()) => {
                "element"
            }
            "callers" | "explain_function" => "function",
            _ => return self.failure("INVALID_INTENT").await,
        };
        if let Err(code) = self
            .check_target(
                &args.node_id,
                &args.revision,
                args.page_id.as_deref(),
                Some(kind),
            )
            .await
        {
            return self.failure(code).await;
        }
        let index = match self
            .coordinator
            .run(None, move || ctx.ct.is_cancelled())
            .await
        {
            Ok(p) => p.index,
            Err(code) => return self.failure(code).await,
        };
        let root = self.root.clone();
        let data = index.clone();
        let result = tokio::task::spawn_blocking(move || {
            data.context(
                &root,
                crate::context::ContextRequest {
                    node_id: &args.node_id,
                    revision: &args.revision,
                    intent: &args.intent,
                    page_id: args.page_id.as_deref(),
                    event: args.event.as_deref(),
                    snippets: args.include_snippets,
                },
            )
            .map(|mut data| {
                if args.compact {
                    crate::insights::compact(&mut data);
                }
                data
            })
        })
        .await
        .unwrap_or(Err("INVALID_GRAPH"));
        self.render(Some(&index), result, None, budget)
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for Server {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("veylith", env!("CARGO_PKG_VERSION")))
    }
}
