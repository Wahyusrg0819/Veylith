<h1 align="center">
  <img src="assets/veylith-logo.svg" alt="Veylith MCP" width="640">
</h1>

<p align="center">
  <strong>Trace HTML events, JavaScript calls, and dependencies between build chunks.</strong><br>
  A local code intelligence server for OpenCode Rune, Codex, and other MCP clients.
</p>

<p align="center">
  <a href="#quickstart">Quickstart</a> ·
  <a href="#automatic-workspaces-in-opencode-rune">Rune workspaces</a> ·
  <a href="#worked-example">Event tracing</a> ·
  <a href="#local-build-dependencies">Chunk mapping</a> ·
  <a href="#mcp-tools">MCP tools</a> ·
  <a href="#troubleshooting">Troubleshooting</a> ·
  <a href="#development">Development</a>
</p>

Veylith builds a persistent graph of local HTML and JavaScript, including minified bundles. An agent can follow a button's click handler to a specific call site, or find which entry loads a feature on demand using a Vite manifest or Webpack stats. Each relationship includes evidence you can check against the indexed revision.

In OpenCode Rune, register Veylith once. The server follows the project you open and keeps each workspace's index and approved files separate.

**0.1.0 preview** · Windows x64 · Rust · MCP over stdio · Result schema 1.1

The server runs as a single executable. Parsing and indexing work offline without a language model, an embedding service, a database server, Node.js, or Python. Veylith never runs the code it analyzes.

## Quickstart

### 1. Build the server

Install stable Rust 1.100 or later with the `x86_64-pc-windows-msvc` target and the C++ workload in Visual Studio Build Tools. In PowerShell, run the following commands from the directory where you keep your projects.

```powershell
git clone https://github.com/Wahyusrg0819/Veylith.git
Set-Location Veylith
cargo build --release --locked
Resolve-Path .\target\release\veylith.exe
Resolve-Path .\tests\fixtures\small
```

The last two commands print the absolute paths you need for the client configuration. Once dependencies are cached, add `--offline` to the build command to work without a network connection.

### 2. Connect one MCP client

Both examples assume a checkout at `D:\Veylith`. Replace the executable path with the one printed above. Rune follows the directory you open. The Codex example uses a fixed path to [two synthetic files](tests/fixtures/small). Merge the Veylith entry into your existing settings and start a new session.

<details open>
<summary><strong>OpenCode Rune</strong> · tested with CLI 2.6.7</summary>

Register the server once in [your global configuration](https://opencode.ai/docs/config/) at `~/.config/opencode/opencode.json`. Check project settings for older entries that pin a fixed root. Rune may prefix tool names with `veylith_`.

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
        "timeout": { "execution": 15000 }
      }
    }
  }
}
```

[Copy the Rune example](examples/opencode.json) · [Verify automatic workspace selection](#automatic-workspaces-in-opencode-rune)

</details>

<details>
<summary><strong>Codex</strong> · project configuration</summary>

In a trusted project, add the following entry to [the Codex MCP configuration](https://developers.openai.com/codex/mcp/) in `.codex/config.toml`.

```toml
[mcp_servers.veylith]
command = 'D:\Veylith\target\release\veylith.exe'
args = ['--root', 'D:\Veylith\tests\fixtures\small']
env_vars = ["LOCALAPPDATA"]
startup_timeout_sec = 15
tool_timeout_sec = 45
```

Run `codex mcp get veylith` from the project directory to check the settings. Call `status` in a new session to verify that the server responds.

[Copy the Codex example](examples/codex.toml)

</details>

### 3. Ask a question

For the example, open `tests/fixtures/small` as the Rune workspace or use the fixed Codex example. If Rune opens the repository root, prefix each filename in the prompt with `tests/fixtures/small/`.

> Use Veylith to check the index status. You may index only profile.html and profile.js. Trace the click on the Simpan button. Show the handler, the function it calls, the index revision, and the evidence for each step. Keep the page closed.

Opening a folder does not scan it. The first index requires an explicit `index_project` call. Approve the file list separately for each project. An initial request without `files` covers all supported HTML and JavaScript in that root.

## Automatic workspaces in OpenCode Rune

With [directory-specific connections](https://opencode.ai/docs/mcp-servers/), `"cwd": "."` starts Veylith in the open workspace and `"pool": false` keeps connections separate. The `--workspace` flag binds each process to that directory for its lifetime. You can switch projects without editing the configuration.

Call `status` after opening a project. The response should show `data.root_mode` as `workspace`. Use the top-level `workspace_id` and `revision` together when citing results.

| Action | What to expect |
| --- | --- |
| Open project A for the first time | `data.status` is `unindexed`. Approve the file list and call `index_project`. |
| Open project B | B has a different `workspace_id` and its own file scope. Never reuse A's node IDs in B. |
| Return to A | `status` reports A's last published revision. In automatic mode, the next data query checks the approved files for changes. |

**Upgrading from a fixed root.** Replace the old `--root` and path arguments with `--workspace` in the Rune entry. Check for a conflicting project override, then reconnect once. The fixed and workspace modes use separate caches, so the first workspace session may need a new index. The old cache stays intact. Workspace mode rejects a drive root or home directory.

## Worked example

The [profile page](tests/fixtures/small/profile.html) contains two buttons. **Simpan** means Save and **Batal** means Cancel. Only Simpan has a registered click listener in the [sample script](tests/fixtures/small/profile.js).

```mermaid
flowchart LR
    button["Simpan · #save"] -->|HAS_LISTENER| listener["click"]
    listener -->|HANDLED_BY| handler["onSave()"]
    handler -->|CALLS| message["showConfirmation(message)"]
```

| Review question | Evidence in the sample |
| --- | --- |
| Which element receives the listener? | The [button with ID save](tests/fixtures/small/profile.html#L6) is selected at [registration](tests/fixtures/small/profile.js#L7). |
| Where is the message chosen? | [`onSave`](tests/fixtures/small/profile.js#L4-L6) passes a fixed message to `showConfirmation`. |
| Where does the message go? | [`showConfirmation`](tests/fixtures/small/profile.js#L1-L3) sets the `textContent` of `#confirmation`. |
| Did the user see the message? | Static evidence ends at the assignment. A UI test on the same source version is needed to confirm what appeared. |

For a change review, record the source commit or snapshot, index `revision`, relative file, location, `evidence_id`, and resolution for each claim. The revision identifies an index snapshot and is distinct from a Git commit. JavaScript locations are zero-based UTF-8 byte ranges with an exclusive end. For minified code, keep the location in the actual bundle.

## MCP tools

Start with `search`. For event paths and function calls, use `get_context`. For build chunks, use `relationships`. Pass the returned node ID and revision together. Request a snippet only when you need to check a specific expression.

| Tool | Purpose | Example arguments |
| --- | --- | --- |
| `status` | Read index state, scope, coverage, and active work without scanning files. | `{}` |
| `index_project` | Create or refresh the approved subset. | `{"files":["profile.html","profile.js"]}` |
| `search` | Find elements, CSS selectors, functions, symbols, label text, files, or build chunks. | `{"kind":"selector","query":"#save"}` |
| `get_context` | Follow a button event. For functions, use `callers` or `explain_function`. | `{"node_id":"<button>","revision":"<rev>","intent":"event_flow","event":"click"}` |
| `relationships` | Follow incoming edges to a handler or outgoing edges from a node. | `{"node_id":"<handler>","revision":"<rev>","direction":"incoming","event":"click"}` |
| `inspect` | Check an individual node, its evidence, and an optional source snippet. | `{"node_id":"<handler>","revision":"<rev>","include_snippet":true}` |

### Reading the results

- **Resolved** means the analyzer identified a target under its static rules. Guards, event propagation, and execution order can still affect runtime behavior.
- **Candidate** means a possible relationship has supporting evidence. Passing a callback does not prove it ran.
- **Unresolved** means the evidence cannot establish a target. An empty path alone cannot rule out a handler.

Default results are capped at 8 KiB with an estimated budget of 2,000 tokens. Check `coverage`, `warnings`, `truncated`, and any reported limitations. To continue a search, pass `next_cursor` as `cursor` with the other parameters unchanged.

**Current limits.** Veylith reports bundle positions. It does not map them back through source maps. Cross-file ES module imports, collective listener registration through `querySelectorAll`, and multi-stage callback forwarding can leave paths incomplete.

## Local build dependencies

Veylith maps dependencies between chunks from **local build reports**. A report can show which entry imports a settings view and which chunks it shares with other views. The server never follows asset names to open or execute the emitted code. A dynamic import records a possible load. Whether the application requested it at runtime requires separate evidence.

| Build report | Supported evidence |
| --- | --- |
| [Vite manifest](https://vite.dev/guide/backend-integration) produced by `build.manifest` | `imports` and `dynamicImports` refer to keys in the same manifest. Use `.vite/manifest.json` or `vite-manifest.json`. |
| [Webpack stats](https://webpack.js.org/api/stats/) from a single compilation | Save as `webpack-stats.json` or `stats.json`. Include IDs, chunks, chunk relations, modules and reasons. Each chunk uses its first emitted JavaScript filename as its label. |

### Map a local build

Ordinary directory discovery skips JSON. Open the project containing the report and explicitly include its relative path in `index_project.files`. For a Vite build, try this prompt in Rune.

> Check Veylith's workspace status. I approve indexing only dist/.vite/manifest.json. Find the chunk whose emitted name contains assets/main-. List its direct static and dynamic imports separately. Cite the revision, report filename, and JSON Pointer for each relationship. Flag any unresolved references.

The equivalent MCP calls for an example build are below. For Webpack, use the path to your stats file and a matching emitted name such as `main.js`.

| Tool | Arguments |
| --- | --- |
| `status` | `{}` |
| `index_project` | `{"files":["dist/.vite/manifest.json"]}` |
| `search` | `{"kind":"chunk","query":"assets/main-"}` |
| `relationships` | `{"node_id":"<id from search>","revision":"<same revision>","direction":"outgoing","depth":1}` |

Search matches a substring of the emitted asset name. Use `incoming` for dependents. Filter with `"types":["DYNAMIC_IMPORT"]` to isolate dynamic imports. Each hop counts toward depth. The evidence includes the report file, an evidence ID and a JSON Pointer into that revision of the report. `inspect` returns graph facts without a raw report snippet.

- `IMPORTS` records Vite static imports or supported active Webpack ES module reasons.
- `DYNAMIC_IMPORT` records Vite dynamic imports or explicit Webpack `import()` reasons. Webpack module links require a unique chunk at each endpoint.
- `CHUNK_CHILD` records Webpack parent/child topology. A child edge alone cannot establish an `import()` call.

For example, the [synthetic Vite test](tests/stdio.rs) produces this graph. The entry imports the shared chunk directly and loads the feature through a dynamic import. The feature also depends on the shared chunk.

```mermaid
flowchart LR
    main["assets/main-a.js"] -->|IMPORTS| base["assets/base.js"]
    main -->|DYNAMIC_IMPORT| lazy["assets/lazy.mjs"]
    lazy -->|IMPORTS| base
```

In this example, the dynamic edge points to `/src~1main.js/dynamicImports/0` in the manifest. The `~1` represents the slash in the manifest key `src/main.js`.

Missing references and ambiguous module ownership produce partial coverage. Omitted Webpack stats fields can hide relationships. A JavaScript bundle alone cannot supply this build graph. Each report is independent, even when two builds emit the same filename. On-demand refresh rechecks previously selected reports. If a report changes, repeat the search to get the new revision. A rebuild clears the report selection.

## Indexing and privacy

Veylith parses HTML with `scraper` and JavaScript with OXC. It stores graph facts in redb and releases the syntax trees after analysis. BLAKE3 tracks content changes. After initial indexing, data queries refresh the approved scope on demand. Append `--manual` to either launch command to require an explicit refresh.

- **Local scope.** The server reads local files under the selected root and does not download external scripts. Paths in tool requests are relative to the root.
- **Model context.** The MCP client controls which results reach a model provider. Treat source text as untrusted input. Prefer evidence references and short, relevant snippets over copying full files.
- **Storage.** The index lives in `%LOCALAPPDATA%\Veylith\indexes\<workspace_id>\v1.redb`. Verify the workspace ID and close the owning server before removing a cache.

## Troubleshooting

| Symptom | What to do |
| --- | --- |
| No tools appear | Verify the absolute executable path and launch mode. Reconnect the server and call `status`. The executable expects an MCP client on stdio. |
| Rune uses an old folder | Check for a project override using `--root`. Use `--workspace` with `cwd` set to `.` and `pool` set to `false`. Reconnect and compare workspace IDs. |
| No chunks appear | Confirm the report was explicitly indexed. Search by emitted filename and check `coverage.issues` for `INVALID_BUILD_METADATA` or `UNRESOLVED_CHUNK`. |
| `NOT_INDEXED` | Confirm the allowed scope and call `index_project`. |
| `STALE_SOURCE` or `STALE_REVISION` | Discard the old evidence. Refresh the same subset if needed, then search again for the current node ID and revision. |
| `INVALID_CURSOR` | Restart the search on the current revision. |
| `WORKSPACE_BUSY` | Reuse the session that owns the index or close it before opening another connection for the same root. |

A full rebuild with `{"mode":"rebuild"}` requires permission for the entire root. To disconnect, remove the Veylith server entry from the host configuration and close the session.

## Development

```powershell
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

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

### Repository layout

| Directory | Contents |
| --- | --- |
| [`src/`](src/) | Rust analysis, graph traversal, context, storage, Windows support, and MCP transport. |
| [`tests/`](tests/) | Rust integration tests and [synthetic fixtures](tests/fixtures/). |
| [`scripts/`](scripts/) | Windows checks, Rune integration tests, and benchmarks. |
| [`examples/`](examples/) | Client configuration templates with sample paths. |
| [`assets/`](assets/) | Original [octopus icon](assets/veylith-icon.svg) and [Veylith logo](assets/veylith-logo.svg) in SVG. |
