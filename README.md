<h1 align="center">
  <img src="assets/veylith-logo.svg" alt="Veylith MCP" width="640">
</h1>

<p align="center">
  <strong>Trace a click from an HTML element to the JavaScript it calls.</strong><br>
  A local code intelligence server for OpenCode Rune, Codex, and other MCP clients.
</p>

<p align="center">
  <a href="#quickstart">Quickstart</a> ·
  <a href="#worked-example">Worked example</a> ·
  <a href="#mcp-tools">MCP tools</a> ·
  <a href="#troubleshooting">Troubleshooting</a> ·
  <a href="#development">Development</a>
</p>

Veylith builds a persistent graph of local HTML and JavaScript, including minified bundles. An agent can look up a button, follow its event listeners, and cite the exact call site without reading an entire bundle into the conversation. The same graph can answer the reverse question of which elements use a given handler.

**0.1.0 preview** · Windows x64 · Rust · MCP over stdio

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

Choose a setup below. Both examples assume a checkout at `D:\Veylith` and restrict the example server to [two synthetic files](tests/fixtures/small). Replace both paths with the ones printed above. Merge the Veylith entry into your existing settings and start a new session. Use one running server per root.

<details open>
<summary><strong>OpenCode Rune</strong> · tested with CLI 2.6.7</summary>

Add the server to [your project configuration](https://opencode.ai/docs/config/) at `.opencode/opencode.json`. The client may prefix tool names with `veylith_`.

```json
{
  "mcp": {
    "servers": {
      "veylith": {
        "type": "local",
        "codemode": false,
        "pool": false,
        "command": [
          "D:\\Veylith\\target\\release\\veylith.exe",
          "--root",
          "D:\\Veylith\\tests\\fixtures\\small"
        ],
        "timeout": { "execution": 15000 }
      }
    }
  }
}
```

[Copy the Rune example](examples/opencode.json)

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

Send this prompt to your agent when the server root is the sample folder.

> Use Veylith to check the index status. You may index only profile.html and profile.js. Trace the click on the Simpan button. Show the handler, the function it calls, the index revision, and the evidence for each step. Keep the page closed.

The first index requires an explicit `index_project` call. When you switch to your own project, choose the smallest appropriate root and approve the file list before indexing. An initial request without `files` covers every supported file in the root.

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

Once the index is ready, start with `search` and `get_context`. Use the returned node ID and revision together. Request a snippet only when you need to check a specific expression.

| Tool | Purpose | Example arguments |
| --- | --- | --- |
| `status` | Read index state, scope, coverage, and active work without scanning files. | `{}` |
| `index_project` | Create or refresh the approved subset. | `{"files":["profile.html","profile.js"]}` |
| `search` | Find elements, CSS selectors, functions, symbols, label text, or files. | `{"kind":"selector","query":"#save"}` |
| `get_context` | Follow a button event. For functions, use `callers` or `explain_function`. | `{"node_id":"<button>","revision":"<rev>","intent":"event_flow","event":"click"}` |
| `relationships` | Follow incoming edges to a handler or outgoing edges from a node. | `{"node_id":"<handler>","revision":"<rev>","direction":"incoming","event":"click"}` |
| `inspect` | Check an individual node, its evidence, and an optional source snippet. | `{"node_id":"<handler>","revision":"<rev>","include_snippet":true}` |

### Reading the results

- **Resolved** means the analyzer identified a target under its static rules. Guards, event propagation, and execution order can still affect runtime behavior.
- **Candidate** means a possible relationship has supporting evidence. Passing a callback does not prove it ran.
- **Unresolved** means the evidence cannot establish a target. An empty path alone cannot rule out a handler.

Default results are capped at 8 KiB with an estimated budget of 2,000 tokens. Check `coverage`, `warnings`, `truncated`, and any reported limitations. To continue a search, pass `next_cursor` as `cursor` with the other parameters unchanged.

**Current limits.** Veylith reports bundle positions. It does not map them back through source maps. Cross-file ES module imports, collective listener registration through `querySelectorAll`, and multi-stage callback forwarding can leave paths incomplete.

## Indexing and privacy

Veylith parses HTML with `scraper` and JavaScript with OXC. It stores graph facts in redb and releases the syntax trees after analysis. BLAKE3 tracks content changes. After initial indexing, data queries refresh the approved scope on demand. Append `--manual` after the root path to require an explicit refresh.

- **Local scope.** The server reads local files under the selected root and does not download external scripts. Paths in tool requests are relative to the root.
- **Model context.** The MCP client controls which results reach a model provider. Treat source text as untrusted input. Prefer evidence references and short, relevant snippets over copying full files.
- **Storage.** The index lives in `%LOCALAPPDATA%\Veylith\indexes\<workspace_id>\v1.redb`. Verify the workspace ID and close the owning server before removing a cache.

## Troubleshooting

| Symptom | What to do |
| --- | --- |
| No tools appear | Verify the absolute executable and root paths. Start a new client session and call `status`. The executable expects an MCP client on stdio. |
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
