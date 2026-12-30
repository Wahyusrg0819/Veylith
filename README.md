<h1 align="center">
  <img src="assets/veylith-logo.svg" alt="Veylith MCP" width="490">
</h1>

<p align="center">
  <strong>Follow a click from an HTML button to the JavaScript it calls.</strong><br>
  Search local code and trace dependencies in Codex, OpenCode Rune or another MCP client.
</p>

<p align="center">
  <code>v0.3.0 preview</code> &nbsp; <code>Windows x64</code> &nbsp; <code>Rust</code> &nbsp; <code>MCP stdio</code> &nbsp; <code>Schema 1.2</code>
</p>

<p align="center">
  <a href="#quickstart">Quickstart</a> ·
  <a href="#benchmarks">Benchmarks</a> ·
  <a href="#native-search">Search</a> ·
  <a href="#chunk-mapping">Chunk mapping</a> ·
  <a href="#index-health-and-graph">Dashboard</a> ·
  <a href="#mcp-tools">MCP tools</a> ·
  <a href="#troubleshooting">Troubleshooting</a>
</p>

## What's new in 0.3.0

| If you want to… | Start here |
| --- | --- |
| Find a symbol, selector or phrase | [Query planner](#native-search) chooses graph lookup, local concept search or embedded ripgrep. |
| Work with frontend components | [Language support](#indexing-and-privacy) covers JS, TypeScript, JSX, TSX and inline Vue and Svelte scripts. |
| Check what changed | [Index health](#index-health-and-graph) shows coverage, unresolved links and the last 16 revisions. Unaffected module links can be reused. |
| Trace a call with fewer tokens | [Compact context](#reading-the-results) retains the evidence trail and the conditions on each link. |
| Use the same setup across projects | [Rune integration](#automatic-workspaces-in-opencode-rune) includes a native plugin, a skill, global guidance and a diagnostic script. |

**Measured through Codex** on the two-file example, repeated regex searches fell from **3.39 to 1.66 ms**. The first literal search rose from **3.48 to 4.21 ms**. [See the full before-and-after results](#benchmarks).

## Worked example

What happens when someone clicks **Simpan**? The [sample HTML](tests/fixtures/small/profile.html#L6) and [JavaScript](tests/fixtures/small/profile.js) produce this static path.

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

The [listener](tests/fixtures/small/profile.js#L7) registers `onSave`. That [handler](tests/fixtures/small/profile.js#L4-L6) calls [`showConfirmation`](tests/fixtures/small/profile.js#L1-L3), which sets the text of `#confirmation`. Veylith reads the files without running them. A UI test can confirm what appeared in the browser.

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

## Benchmarks

### v0.2.0 vs v0.3.0 in Codex

We ran both Windows release binaries through the **Codex app server** against [`profile.html`](tests/fixtures/small/profile.html) and [`profile.js`](tests/fixtures/small/profile.js). These are median tool round trips with no model generation. A negative change means lower latency.

![Codex median search latency by version. Repeated regex searches took 50.9% less time and first literal searches took 20.8% more time.](assets/search-latency-0.3.0.svg)

| Search | First v0.2.0 | First v0.3.0 | Change | Repeat v0.2.0 | Repeat v0.3.0 | Change |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Function | 2.32 ms | 2.00 ms | −13.7% | 1.81 ms | 1.67 ms | −7.9% |
| CSS selector | 2.65 ms | 1.94 ms | −26.7% | 2.37 ms | 1.69 ms | −28.9% |
| Chunk | 2.35 ms | 2.00 ms | −14.9% | 1.75 ms | 1.65 ms | −5.8% |
| Literal | 3.48 ms | 4.21 ms | +20.8% | 2.80 ms | 1.62 ms | −42.2% |
| Regex | 4.24 ms | 4.52 ms | +6.7% | 3.39 ms | 1.66 ms | −50.9% |

**First** measures the first request of each kind in a fresh run. **Repeat** measures the next 20 requests of that kind. Each version had 8 first and 160 repeated samples per kind. All **840 search checks per version** passed.

### Indexing and updates

| Codex operation | v0.2.0 | v0.3.0 | Change |
| --- | ---: | ---: | ---: |
| Initial index, search run | 6.37 ms | 7.02 ms | +10.1% |
| Initial index, edit run | 8.02 ms | 7.25 ms | −9.5% |
| Index unchanged files | 1.97 ms | 1.88 ms | −4.7% |
| Refresh after an HTML edit | 5.82 ms | 5.51 ms | −5.3% |
| Refresh after a JS edit | 6.09 ms | 5.82 ms | −4.5% |

Initial indexing varied between runs. The edit test alternated changes to private copies of the two files. All **336 edit checks per version** passed. Both tests use a small fixture, so these timings cannot predict performance on large bundles.

### Context size

For the same Simpan click path, compact mode used **21.2% fewer estimated tokens** than v0.2.0. The benchmark checked that the compact response kept the same ordered evidence IDs as the full response.

| Response | Estimated tokens | Median time through Codex |
| --- | ---: | ---: |
| v0.2.0 full | 1,334 | 2.12 ms |
| v0.3.0 full | 1,358 | 1.98 ms |
| v0.3.0 compact | **1,051** | **1.89 ms** |

The estimate divides serialized tool response bytes by four. Actual token counts depend on the model and client.

<details>
<summary><strong>Direct MCP results without the Codex host</strong></summary>

These runs used the same two files over stdio. All **2,520 search checks per version** passed across 24 paired runs.

| Search | First v0.2.0 | First v0.3.0 | Change | Repeat v0.2.0 | Repeat v0.3.0 | Change |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Function | 1.25 ms | 1.26 ms | +1.0% | 1.21 ms | 1.19 ms | −1.2% |
| CSS selector | 2.05 ms | 1.33 ms | −35.2% | 1.96 ms | 1.20 ms | −38.8% |
| Chunk | 1.25 ms | 1.27 ms | +2.0% | 1.22 ms | 1.17 ms | −4.3% |
| Literal | 2.40 ms | 2.50 ms | +4.2% | 2.23 ms | 1.17 ms | −47.6% |
| Regex | 3.21 ms | 3.05 ms | −5.1% | 2.80 ms | 1.17 ms | −58.3% |

| Direct MCP operation | v0.2.0 | v0.3.0 | Change |
| --- | ---: | ---: | ---: |
| Initial index | 5.63 ms | 5.33 ms | −5.2% |
| Index unchanged files | 1.20 ms | 1.21 ms | +0.6% |
| Full click context | 1.43 ms | 1.39 ms | −2.5% |

</details>

<details>
<summary><strong>Method, raw data, p95 timings and reproduction</strong></summary>

The [benchmark driver](scripts/bench_codex.py) alternates the order of the binaries, uses a new private cache per run and compares source hashes. Each report includes the release binary hash and the sample count for each operation. Percentage changes use the unrounded medians.

| Workload | Paired runs | v0.2.0 | v0.3.0 |
| --- | ---: | --- | --- |
| Codex · search | 8 | [Before](benchmarks/host-before-0.2.0.json) | [After](benchmarks/host-after-0.3.0.json) |
| Codex · edits | 8 | [Before](benchmarks/host-edit-before-0.2.0.json) | [After](benchmarks/host-edit-after-0.3.0.json) |
| Direct MCP · search | 24 | [Before](benchmarks/codex-before-0.2.0.json) | [After](benchmarks/codex-after-0.3.0.json) |

Build [the baseline](https://github.com/Wahyusrg0819/Veylith/commit/01cffa88f12bd3a51ad1a265ea5e5243338d8aeb) in a separate worktree. The Codex commands require a CLI with the experimental `mcpServer/tool/call` API. We used Codex CLI `0.180.0-alpha.5.1`. Python 3.12 runs the comparison. The optional `psutil` package enables memory measurements.

```powershell
git worktree add --detach ..\veylith-020 01cffa8
cargo build --release --locked --manifest-path ..\veylith-020\Cargo.toml
cargo build --release --locked
$old = '..\veylith-020\target\release\veylith.exe'
$new = '.\target\release\veylith.exe'
python -B scripts/bench_codex.py $new target/host-after.json --before-binary $old --baseline target/host-before.json --codex --runs 8 --rounds 21
python -B scripts/bench_codex.py $new target/edit-after.json --before-binary $old --baseline target/edit-before.json --codex --edits --runs 8 --rounds 21
python -B scripts/bench_codex.py $new target/direct-after.json --before-binary $old --baseline target/direct-before.json --runs 24 --rounds 21
```

The [CI workflow](.github/workflows/benchmark.yml) compares direct MCP search and edit timings on relevant pushes to `main` and pull requests. The local driver also accepts `--max-regression <percent>` as an optional median threshold.

</details>

<details>
<summary><strong>Earlier results · 64 and 500 files on v0.2.0</strong></summary>

These figures compare v0.2.0 with an older build. The v0.3.0 measurements above used a different workload.

The [benchmark harness](scripts/compare.py) compares release binaries over MCP stdio on Windows x64. Each run starts with a fresh cache and includes on-demand file verification. Both synthetic workloads contain about 8 MB of single-line JavaScript.

| Median latency | 64 files · before → 0.2.0 | 500 files · before → 0.2.0 |
| --- | ---: | ---: |
| Initial index | 6.95 s → **1.68 s** | 38.78 s → **8.39 s** |
| Refresh after one edit | 243 ms → **189 ms** | 543 ms → **437 ms** |
| Exact symbol | 28.49 ms → **9.53 ms** | 166.65 ms → **114.98 ms** |
| Label substring | 29.71 ms → **9.46 ms** | 168.75 ms → **113.83 ms** |

The 500-file run linked **499 of 499** explicit dynamic imports without a manifest. The [chain test](src/storage/tests.rs) also checks every target and byte range. Results on other hardware or applications will vary.

[Raw measurements and p95 latencies](benchmarks/windows-x64-0.2.0.json) · [Baseline commit](https://github.com/Wahyusrg0819/Veylith/commit/817437f0514522a10384995fa03f45ee4fa4eb5e)

**Method and reproduction**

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

## Native search

Omit `kind` or pass `"kind":"auto"` to let the query planner choose. Check `data.plan` to see which engine answered and whether the planner used a fallback.

| Goal | `search` arguments | How Veylith looks it up |
| --- | --- | --- |
| Find a known function | `{"query":"onSave"}` | Exact symbol lookup |
| Find an element | `{"query":"#save"}` | CSS selector |
| Match a concept | `{"kind":"semantic","query":"tombol simpan"}` | Local concept vectors |
| Match source text | `{"query":"literal:addEventListener"}` | Embedded ripgrep |
| List indexed chunks | `{"query":"chunks"}` | Chunk inventory |

For an ambiguous word, the planner tries labels, then related concepts, then a literal search. Multiword queries start with concepts. Regex matching requires an explicit request.

<details>
<summary><strong>Explicit search kinds and examples</strong></summary>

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

</details>

<details>
<summary><strong>Ranking, cache, limits and pagination</strong></summary>

**Semantic search** builds sparse vectors on demand from identifiers, node types, selectors and nearby labels. A small English–Indonesian vocabulary maps words such as `simpan`, `save` and `persist` to the same concept. The engine ranks results by cosine similarity with a frequency-weighted query. It runs locally without a model download. Unfamiliar synonyms and mangled names can reduce recall.

**Repeated searches** can reuse up to 24 small result pages per server. The server checks the current scope, revision and query parameters before reusing a page.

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

Each successfully parsed external script represents a potential chunk. A single file can contain many modules. Static analysis cannot establish which chunks a browser actually requested.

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

## Index health and graph

Select a node to see its incoming and outgoing links, source ranges and evidence IDs. The preview below shows `onSave` in the two-file example.

[![Offline Veylith dashboard showing 17 nodes and 18 relationships, with onSave selected and its three connections in the sidebar](assets/dashboard-0.3.0.png)](assets/dashboard-0.3.0.png)

### Try the offline dashboard

After a release build, run these commands with Python 3.12 and PowerShell. The demo uses a private cache and only the two profile fixtures.

```powershell
python -B scripts/demo_dashboard.py target/release/veylith.exe evidence/veylith.html
Invoke-Item .\evidence\veylith.html
```

| `status` arguments | What the published snapshot tells you |
| --- | --- |
| `{"view":"health"}` | Parsed and failed files, skipped items, node kinds, resolved edges, candidates and diagnostics |
| `{"view":"history"}` | Up to 16 recent revisions, timestamps and file counts. A rebuild starts a new history. |
| `{"view":"doctor"}` | Available engines, root mode, graph integrity and recovery state |

<details>
<summary><strong>Export a workspace or organize local caches</strong></summary>

Close the connection that owns the index first. Run `veylith --workspace --dashboard` from the indexed directory. For a fixed root, use `veylith --root <absolute-path> --dashboard`. Save stdout as UTF-8 HTML outside the indexed directory. The preview includes up to 1,200 nodes and 2,400 edges. Keep the export private because it contains file names and graph labels.

`python scripts/workspaces.py` lists local cache IDs, sizes and modification times. Add `--id <unique-prefix> --pin --label "My project"` to organize a workspace. Use `--no-pin` to remove a pin. The catalog never opens source files or exposes other workspaces to MCP clients.

</details>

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

| Evidence level | Meaning |
| --- | --- |
| **2 · Resolved** | Static rules identify a target. Guards and event propagation can still affect execution. |
| **1 · Candidate** | Evidence suggests a possible link. A callback passed as an argument may never run. |
| **0 · Unresolved** | Evidence is missing or ambiguous. An empty path alone cannot rule out a handler. |

The score describes static evidence. It cannot predict whether a call ran.

Add `"compact":true` to `get_context` to remove repeated fields. Each path keeps its locator, evidence ID, guards and limitations. To reconstruct a path, append `edge.evidence_id` to `ancestors`. A missing edge file inherits the row file. Missing flags are false. Keep the default full format when you need every endpoint and source ID.

For a review, record the Git commit, index `revision`, relative file, locator, `evidence_id` and resolution. A revision identifies one index snapshot. JavaScript locators use zero-based UTF-8 byte offsets with an exclusive end.

Check `coverage`, `warnings` and `truncated` before interpreting missing results. Default responses have an 8 KiB limit and an estimated budget of 2,000 tokens.

## Indexing and privacy

| Input | Coverage |
| --- | --- |
| HTML | DOM structure, elements and supported script registrations through `scraper` |
| JavaScript, TypeScript, JSX and TSX | OXC parses functions, calls and explicit relative imports. Type-only imports are skipped. |
| Vue and Svelte | Inline script blocks keep their original byte offsets. Mixed languages, external blocks and ambiguous spans can produce diagnostics. Template compilation and framework expressions are outside this analysis. |

Veylith stores graph facts in redb, releases syntax trees after analysis and uses BLAKE3 hashes to detect changes.

- **Scope** · Paths are relative to the selected root. References never authorize additional reads. The server does not download remote scripts.
- **Refresh** · Data queries check approved files on demand. Add `--manual` to the launch arguments to require an explicit refresh.
- **Storage** · The cache is at `%LOCALAPPDATA%\Veylith\indexes\<workspace_id>\v2.redb`. Version 0.3 reads compatible 0.2.0 snapshots. History is recorded on new publications. Unaffected module links are reused across changes. Importers, re-exports and runtime-dependent links are reconsidered when needed.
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

The [global Rune integration](integrations/rune/global) includes a server plugin, skill template and a marked instruction block. The plugin adds a short hint for relevant prompts when Rune advertises Veylith. It does not start indexing. Skill invocation follows the agent and its permissions.

<details>
<summary><strong>Upgrade a managed 0.2.0 installation and run Doctor</strong></summary>

Use this only for an existing managed installation whose server command points to `.veylith\bin\veylith.exe`. For a new installation, use the [Rune quickstart](#2-connect-your-client).

```powershell
cargo build --locked --release
pwsh -NoProfile -File integrations/rune/global/Update-Rune.ps1
```

The updater checks the expected files, backs them up and preserves other instructions and the MCP configuration. It stops on local edits. Reconnect Veylith, then run `pwsh -NoProfile -File scripts/doctor-rune.ps1 -Live` inside the workspace to check files, plugin, skill and MCP connection. An idle server may still be initializing.

</details>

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
| Missing tools or an old schema | Check the executable path, reconnect the client and call `status`. Expect server `0.3.0` and schema `1.2` for this version. |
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
| `node integrations/rune/global/Test-Hook.mjs` | Check prompt routing, opt-outs and deduplication in the native Rune plugin. |
| `pwsh -NoProfile -File integrations/rune/global/Test-Rune.ps1` | Verify the installed global integration in isolated workspaces. Use `-ColdStart` to check automatic connection. |
| `pwsh -NoProfile -File scripts/test-rune.ps1 -Release -Restart` | MCP discovery, evidence, and restart behavior on Rune. Pass `-Rune` to override the CLI path. |
| `pwsh -NoProfile -File scripts/test-rune.ps1 -Release -BuildReports` | Search synthetic Vite and Webpack reports and verify dynamic import evidence through Rune. |
| `pwsh -NoProfile -File scripts/test-rune.ps1 -Release -SwitchWorkspace` | Open A, B and A with one Rune configuration. Check file isolation and restoration of the first revision. |
| `pwsh -NoProfile -File scripts/test-rune.ps1 -Release -Refresh auto` | On-demand refresh after an offline edit. Use `manual` to test explicit refresh. |
| `pwsh -NoProfile -File scripts/test-cache-acl.ps1 -Release` | Owner-only access to a synthetic Windows cache. |
| `pwsh -NoProfile -File scripts/test-windows-paths.ps1 -Release` | Windows path handling and source replacement. Requires permission to create symbolic links. |
| `pwsh -NoProfile -File scripts/benchmark.ps1 -Smoke` | Short synthetic indexing check. Omit `-Smoke` for the full reference benchmark. |

</details>

[Source](src/) · [Tests](tests/) · [Client templates](examples/) · [Scripts](scripts/) · [Artwork](assets/)
