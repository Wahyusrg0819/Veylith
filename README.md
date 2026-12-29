<h1 align="center">
  <img src="assets/veylith-logo.svg" alt="Veylith MCP" width="560">
</h1>

<p align="center">
  <strong>Trace a click to its JavaScript handler. Find the chunk that loads a feature.</strong><br>
  Local static analysis for Codex, OpenCode Rune and other MCP clients.
</p>

<p align="center">
  <a href="#quickstart">Quickstart</a> ·
  <a href="#native-search">Search</a> ·
  <a href="#chunk-mapping">Chunk mapping</a> ·
  <a href="#mcp-tools">MCP tools</a> ·
  <a href="#benchmarks">Benchmarks</a> ·
  <a href="#troubleshooting">Troubleshooting</a>
</p>

<p align="center">
  <code>0.2.0 preview</code> &nbsp; <code>Windows x64</code> &nbsp; <code>MCP stdio</code> &nbsp; <code>Schema 1.2</code>
</p>

## Worked example

**What happens when someone clicks Simpan?** Veylith connects the button in the [sample HTML](tests/fixtures/small/profile.html#L6) to the listener, handler and call site in the [JavaScript bundle](tests/fixtures/small/profile.js). It reads the approved files without running them.

```mermaid
flowchart LR
    button["Simpan · #save"] -->|HAS_LISTENER| listener["click"]
    listener -->|HANDLED_BY| handler["onSave()"]
    handler -->|CALLS| message["showConfirmation()"]
    classDef entry fill:#123047,color:#f0fbff,stroke:#3586ac
    classDef target fill:#b6ffed,color:#092b36,stroke:#27bfa7
    class button entry
    class message target
```

[Line 7](tests/fixtures/small/profile.js#L7) registers the click listener. [`onSave`](tests/fixtures/small/profile.js#L4-L6) passes a message to [`showConfirmation`](tests/fixtures/small/profile.js#L1-L3), which sets the text of `#confirmation`. A UI test on the same revision can confirm what the user actually saw.

## Quickstart

### 1. Build on Windows

Install stable Rust 1.100 or later for `x86_64-pc-windows-msvc` and the C++ workload in Visual Studio Build Tools. In PowerShell, run the following commands.

```powershell
git clone https://github.com/Wahyusrg0819/Veylith.git
Set-Location Veylith
cargo build --release --locked
Resolve-Path .\target\release\veylith.exe
Resolve-Path .\tests\fixtures\small
```

The last two commands print the paths for your client. Once built, the executable runs offline with no separate ripgrep, Node.js, Python or database installation.

### 2. Connect your client

Choose a setup below. The examples assume `D:\Veylith`. Substitute your paths, merge the entry into your existing configuration and start a new session.

<details>
<summary><strong>Codex</strong> &nbsp;·&nbsp; Pin the server to a fixed directory</summary>

In a trusted project, add this entry to [`.codex/config.toml`](https://developers.openai.com/codex/mcp/). It points to the small synthetic example.

```toml
[mcp_servers.veylith]
command = 'D:\Veylith\target\release\veylith.exe'
args = ['--root', 'D:\Veylith\tests\fixtures\small']
env_vars = ["LOCALAPPDATA"]
startup_timeout_sec = 15
tool_timeout_sec = 45
```

Run `codex mcp get veylith` from the project directory. After reconnecting, call `status` and check that `data.root_mode` is `fixed`.

[Open the Codex template](examples/codex.toml)

</details>

<details>
<summary><strong>OpenCode Rune</strong> &nbsp;·&nbsp; Follow the workspace you open</summary>

Merge this entry into [`~/.config/opencode/opencode.json`](https://opencode.ai/docs/config/). Check for a project override that still passes `--root`. Rune may prefix tool names with `veylith_`.

```json
{
  "mcp": {
    "servers": {
      "veylith": {
        "type": "local",
        "codemode": false,
        "pool": false,
        "cwd": ".",
        "command": [
          "D:\\Veylith\\target\\release\\veylith.exe",
          "--workspace"
        ],
        "timeout": {
          "execution": 15000
        }
      }
    }
  }
}
```

[Open the Rune template](examples/opencode.json) · [Check workspace switching](#automatic-workspaces-in-opencode-rune)

</details>

### 3. Trace your first click

Open [`tests/fixtures/small`](tests/fixtures/small/) in Rune or use the fixed Codex configuration above. Paste this prompt into the client.

> Check Veylith's status. You may index only `profile.html` and `profile.js`. Trace the click on Simpan. Show the handler, its next call and the evidence for each step. Include the index revision and keep the page closed.

If the workspace is the repository root, prefix both filenames with `tests/fixtures/small/`.

> [!IMPORTANT]
> `status` never scans files. Omitting `files` from `index_project` selects the entire supported workspace. For a subset, always list the approved paths and use incremental indexing.

## Native search

Use `search` with the arguments in the right column. Every result belongs to an index revision.

| Find | Arguments |
| --- | --- |
| A button by CSS selector | `{"kind":"selector","query":"#save"}` |
| A function by exact name | `{"kind":"symbol","query":"onSave"}` |
| A case-insensitive label fragment | `{"kind":"text","query":"simpan"}` |
| Literal text inside a bundle | `{"kind":"literal","query":"addEventListener("}` |
| A source pattern | `{"kind":"regex","query":"onSave\\s*\\("}` |
| All indexed chunks | `{"kind":"chunk","query":"*"}` |
| A route or component | `{"kind":"route","query":"/profile"}` or `{"kind":"component","query":"Profile"}` |

**Source search** uses ripgrep's Rust libraries directly. Multiple matches on a single minified line have distinct UTF-8 byte ranges. A hit points to the owning unit or page. Use the graph to check whether two matches are related.

<details>
<summary>Search behavior, limits and pagination</summary>

- `function` and `symbol` use exact name lookups. A bounded trigram index accelerates `text`. Short queries and large graphs can fall back to a label scan.
- `literal` and `regex` search verified HTML and JavaScript, including readable JS files that failed to parse. Build reports and source maps are excluded. Matching is line-oriented and case-sensitive by default. Empty matches are skipped.
- Narrow a source query that exceeds 100,000 matches. For paginated results, pass `next_cursor` as `cursor` and keep all other arguments unchanged.
- `chunk`, `route` and `component` accept a case-sensitive substring or `*` for the full inventory.

</details>

## Chunk mapping

Choose the inputs you have. Veylith keeps the graph from each report separate from the graph derived from JavaScript, even when filenames match.

| Available input | What you can trace |
| --- | --- |
| [Minified JS without a manifest](#mapping-javascript-without-a-manifest) | Relative imports, exported functions and recognized loader patterns |
| [A local build report](#local-build-dependencies) | Dependencies or route membership declared by the build |
| [A bundle and its source map](#source-maps) | Candidate original locations for individual nodes |

### Mapping JavaScript without a manifest

For a build containing an entry, a shared module and a lazy view, use these calls in order. Replace the paths with files you have permission to index.

| Tool | Arguments |
| --- | --- |
| `status` | `{}` |
| `index_project` | `{"files":["dist/main.js","dist/shared.mjs","dist/view.js"]}` |
| `search` | `{"kind":"chunk","query":"dist/main.js"}` |
| `relationships` | `{"node_id":"<entry>","revision":"<rev>","direction":"outgoing","depth":1}` |

Use the node ID and revision returned by `search`. Switch to `incoming` to find dependents, or add `"types":["DYNAMIC_IMPORT"]` to isolate possible lazy loads. The index response reports `chunks` and `chunk_links`.

```mermaid
flowchart LR
    main["main.js"] -->|IMPORTS| shared["shared.mjs"]
    main -.->|DYNAMIC_IMPORT| view["view.js"]
    view -->|IMPORTS| shared
    classDef entry fill:#123047,color:#f0fbff,stroke:#3586ac
    classDef lazy fill:#b6ffed,color:#092b36,stroke:#27bfa7
    class main entry
    class view lazy
```

Each successfully parsed external `.js`, `.mjs` or `.cjs` file represents a potential chunk. A single file can contain many modules. Static analysis cannot establish which chunks a browser actually requested.

<details>
<summary>ES modules, runtime loaders and framework patterns</summary>

| Evidence | How to interpret it |
| --- | --- |
| Explicit relative imports and re-exports | `IMPORTS` connects files. Named, default and namespace imports can also resolve `CALLS` to exported functions. |
| `import("./view.js")` | `DYNAMIC_IMPORT` identifies a possible load. Computed and missing targets can produce `UNRESOLVED_CHUNK`. |
| CommonJS, Webpack, Rspack, Turbopack and Parcel | Recognized `require`, chunk registration, loader and `otherChunks` patterns produce candidates. Ambiguous IDs remain unresolved. |
| `React.lazy`, `defineAsyncComponent`, `dynamic` and route loaders | `ROUTE_COMPONENT` and `LAZY_CHUNK` are candidates when the loader can be associated with an import. |
| Next.js route manifests | `ROUTE_CHUNK` records the JS assets listed for each route. |

Package resolution, import maps, wildcard re-export bindings, unknown loader code and arbitrary runtime expressions can leave gaps. Inline module scripts, framework synthetic events, collective listener registration through `querySelectorAll` and multi-stage callback forwarding can also leave paths incomplete.

</details>

### Local build dependencies

Directory discovery skips JSON. Select the report explicitly in `index_project.files`. For example, use `{"files":["dist/.vite/manifest.json"]}` and search for a chunk with `{"kind":"chunk","query":"assets/main-"}`.

| Build tool | Accepted report | Evidence |
| --- | --- | --- |
| [Vite](https://vite.dev/guide/backend-integration) | `.vite/manifest.json`, `vite-manifest.json` | Static and dynamic imports by manifest key |
| [Webpack](https://webpack.js.org/api/stats/) | `webpack-stats.json`, `stats.json` | Chunk topology and supported module reasons from a single compilation |
| Rspack | `rspack-stats.json` | Compatible Webpack stats fields |
| esbuild | `metafile.json`, `esbuild-meta.json`, `esbuild-metafile.json` | Output imports that match output keys |
| Rollup | `rollup-bundle.json` | A keyed export of `generateBundle` output |
| Next.js | `build-manifest.json`, `app-build-manifest.json` | JS files in each `pages` entry |
| Parcel | `parcel-bundles.json` | A custom export of bundle references |

<details>
<summary>Report formats, evidence pointers and ambiguous references</summary>

**Rollup** expects a JSON object keyed by output filename. Each chunk's `fileName` must match its key. Asset entries are skipped.

```json
{
  "main.js": { "type": "chunk", "fileName": "main.js", "dynamicImports": ["view.js"] },
  "view.js": { "type": "chunk", "fileName": "view.js" }
}
```

**Parcel** expects a list of named bundles with references to other bundle names.

```json
{
  "bundles": [
    { "name": "app.js", "references": ["view.js"] },
    { "name": "view.js", "references": [] }
  ]
}
```

**Webpack and Rspack** use the first emitted JavaScript filename as the chunk label. Include chunk IDs, parent and child lists, modules and reasons. A `CHUNK_CHILD` edge describes topology. Establishing an `import()` requires a supported reason and a unique chunk at each endpoint.

**Evidence** includes the report filename, revision, evidence ID and JSON Pointer. In the [Vite test](tests/stdio.rs), `/src~1main.js/dynamicImports/0` points to the first dynamic import of `src/main.js`. `inspect` returns structural facts without a raw report snippet.

A missing target or ambiguous reference can leave the graph partial. Veylith never opens an asset solely because its name appears in a report. A full rebuild clears the report selection.

</details>

### Source maps

Select the bundle and adjacent map together, for example `{"files":["dist/app.js","dist/app.js.map"]}`. When a node start has a unique exact mapping, `inspect` can return a candidate `original_location` with a zero-based line and UTF-16 column.

Keep the generated bundle's byte range as primary evidence. A map can be stale. Veylith never follows paths to original files or returns embedded source content.

## MCP tools

| Tool | Use it to |
| --- | --- |
| `status` | Check the workspace, scope, revision, coverage and active work without scanning. |
| `index_project` | Create an index or refresh the approved file set. |
| `search` | Find [nodes or source matches](#native-search) and obtain the current revision. |
| `get_context` | Trace an event with `event_flow`, find `callers` or use `explain_function`. |
| `relationships` | Follow incoming or outgoing edges by type and depth. |
| `inspect` | Check a node, its evidence and diagnostics. Set `include_snippet` only when needed. |

<details>
<summary>Trace the sample button with exact MCP arguments</summary>

Start from the [quickstart](#quickstart) example directory. Substitute the returned IDs and use the same revision throughout.

| Tool | Arguments |
| --- | --- |
| `status` | `{}` |
| `index_project` | `{"files":["profile.html","profile.js"]}` |
| `search` | `{"kind":"selector","query":"#save"}` |
| `get_context` | `{"node_id":"<button>","revision":"<rev>","intent":"event_flow","event":"click"}` |
| `inspect` | `{"node_id":"<handler>","revision":"<rev>","include_snippet":true}` |

</details>

### Reading the results

| Resolution | Meaning |
| --- | --- |
| **Resolved** | Static rules identify a target. Guards and event propagation can still affect execution. |
| **Candidate** | Evidence suggests a possible link. A callback passed as an argument may never run. |
| **Unresolved** | Evidence is missing or ambiguous. An empty path alone cannot rule out a handler. |

For a review, record the Git commit, index `revision`, relative file, locator, `evidence_id` and resolution. A revision identifies one index snapshot. JavaScript locators use zero-based UTF-8 byte offsets with an exclusive end.

Check `coverage`, `warnings` and `truncated` before interpreting missing results. Default responses have an 8 KiB limit and an estimated budget of 2,000 tokens.

## Benchmarks

The [benchmark harness](scripts/compare.py) compares release binaries over MCP stdio on Windows x64. Each run starts with a fresh cache and includes on-demand file verification. Both synthetic workloads contain about 8 MB of single-line JavaScript.

| Median latency | 64 files · before → 0.2.0 | 500 files · before → 0.2.0 |
| --- | ---: | ---: |
| Initial index | 6.95 s → **1.68 s** | 38.78 s → **8.39 s** |
| Refresh after one edit | 243 ms → **189 ms** | 543 ms → **437 ms** |
| Exact symbol | 28.49 ms → **9.53 ms** | 166.65 ms → **114.98 ms** |
| Label substring | 29.71 ms → **9.46 ms** | 168.75 ms → **113.83 ms** |

The 500-file run linked **499 of 499** explicit dynamic imports without a manifest. The [chain test](src/storage/tests.rs) also checks every target and byte range. Results on other hardware or applications will vary.

[Raw measurements and p95 latencies](benchmarks/windows-x64-0.2.0.json) · [Baseline commit](https://github.com/Wahyusrg0819/Veylith/commit/817437f0514522a10384995fa03f45ee4fa4eb5e)

<details>
<summary>Method, native search results and reproduction commands</summary>

- **64 files** · Five paired runs in alternating order, with 30 timed queries per kind per run.
- **500 files** · Three runs per binary at different times, with 12 timed queries per kind per run. The final measurement overlapped Rust test activity.
- **Native source search** · Three separate 64-file runs, 20 queries per kind. The baseline lacked both modes. Literal and regex medians were 34.79 ms and 36.66 ms, with p95 values of 169.92 ms and 120.71 ms.

Use Python 3.12 and release binaries from both revisions. Build the baseline in a separate worktree to keep your current checkout intact. The commands below use a new worktree and new report paths.

```powershell
git worktree add --detach ..\veylith-817437f 817437f
cargo build --release --locked --manifest-path ..\veylith-817437f\Cargo.toml
cargo build --release --locked
$old = '..\veylith-817437f\target\release\veylith.exe'
$new = '.\target\release\veylith.exe'
python scripts/compare.py $new --baseline $old --verify-chunks --output target/paired64.json
python scripts/compare.py $new --baseline $old --files 500 --functions 16 --chain --runs 3 --samples 12 --verify-chunks --output target/paired500.json
python scripts/compare.py $new --native --verify-chunks --runs 3 --samples 20 --output target/native.json
```

The second command using `compare.py` alternates the binaries for a fresh paired comparison of the 500-file workload.

</details>

## Indexing and privacy

Veylith parses HTML with `scraper` and JavaScript with OXC. It stores graph facts in redb, releases syntax trees after analysis and uses BLAKE3 hashes to detect changes.

- **Scope** · Paths are relative to the selected root. References never authorize additional reads. The server does not download remote scripts.
- **Refresh** · Data queries check approved files on demand. Add `--manual` to the launch arguments to require an explicit refresh.
- **Storage** · The cache is at `%LOCALAPPDATA%\Veylith\indexes\<workspace_id>\v2.redb`. Version 0.2 leaves v1 caches intact. Index the same approved subset after upgrading.
- **Model context** · The client controls which results reach a model provider. Treat source and labels as untrusted data. Request small snippets only when needed.

<details>
<summary>Index and traversal limits</summary>

| Resource | Limit |
| --- | ---: |
| File / workspace | 32 MiB / 256 MiB |
| JS references, loader calls, lazy links and imported calls | 50,000 per workspace |
| Nodes in a build report | 10,000 per report |
| Links and diagnostics in a build report | 50,000 combined per report |
| Traversal depth / nodes | 8 / 500 |

</details>

### Automatic workspaces in OpenCode Rune

With [directory-specific connections](https://opencode.ai/docs/mcp-servers/), `"cwd": "."` starts Veylith in the open workspace and `"pool": false` keeps connections separate. Each `--workspace` process stays bound to one directory. Verify that `status` shows `data.root_mode` as `workspace`.

| Action | Expected behavior |
| --- | --- |
| Open project A for the first time | A is `unindexed`. Select its approved files. |
| Switch to project B | B has a different `workspace_id` and file scope. Use fresh node IDs. |
| Return to A | A retains its previous revision. The next data query checks for changes. |

To switch from a fixed root, replace `--root` and its path with `--workspace`, check for project overrides and reconnect. Each mode uses a separate cache. Workspace mode rejects drive roots and home directories.

## Troubleshooting

| Symptom | Next step |
| --- | --- |
| Missing tools or an old schema | Check the executable path, reconnect the client and call `status`. Expect server `0.2.0` and schema `1.2` for this version. |
| Rune opens the wrong folder | Check for a project override using `--root`. Compare workspace IDs after reconnecting. |
| No chunks appear | Search `chunk` with `*`. Check that JS parsed or the report was explicitly indexed. Look for `INVALID_BUILD_METADATA` and `UNRESOLVED_CHUNK`. |
| `NOT_INDEXED` | Confirm the approved scope and call `index_project` with that file list. |
| `STALE_SOURCE` or `STALE_REVISION` | Discard old evidence. Refresh the same subset if needed and search again. |
| `INVALID_CURSOR` | Restart the search with the current revision. |
| `WORKSPACE_BUSY` | Reuse the connection that owns the index or close it before opening another. |

A full rebuild requires permission for the entire root. To disconnect, remove the Veylith entry from the client configuration and close the session.

## Development

```powershell
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

<details>
<summary>Windows and Rune integration checks</summary>

The [stdio integration tests](tests/stdio.rs) exercise event paths, revision consistency, response budgets, file scope, and bundle byte offsets. The optional scripts below require PowerShell 7 and a release build. The Rune checks use an isolated profile and a scripted loopback provider. They do not require a paid model account.

| Command | Check |
| --- | --- |
| `pwsh -NoProfile -File scripts/test-rune.ps1 -Release -Restart` | MCP discovery, evidence, and restart behavior on Rune. Pass `-Rune` to override the CLI path. |
| `pwsh -NoProfile -File scripts/test-rune.ps1 -Release -BuildReports` | Search synthetic Vite and Webpack reports and verify dynamic import evidence through Rune. |
| `pwsh -NoProfile -File scripts/test-rune.ps1 -Release -SwitchWorkspace` | Open A, B and A with one Rune configuration. Check file isolation and restoration of the first revision. |
| `pwsh -NoProfile -File scripts/test-rune.ps1 -Release -Refresh auto` | On-demand refresh after an offline edit. Use `manual` to test explicit refresh. |
| `pwsh -NoProfile -File scripts/test-cache-acl.ps1 -Release` | Owner-only access to a synthetic Windows cache. |
| `pwsh -NoProfile -File scripts/test-windows-paths.ps1 -Release` | Windows path handling and source replacement. Requires permission to create symbolic links. |
| `pwsh -NoProfile -File scripts/benchmark.ps1 -Smoke` | Short synthetic indexing check. Omit `-Smoke` for the full reference benchmark. |

</details>

[Source](src/) · [Tests](tests/) · [Client templates](examples/) · [Scripts](scripts/) · [Artwork](assets/)
