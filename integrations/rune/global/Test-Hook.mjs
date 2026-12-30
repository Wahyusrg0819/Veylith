import assert from "node:assert/strict"
import plugin from "./plugins/veylith.js"

let hook
await plugin.setup({ session: { hook(name, callback) {
  assert.equal(name, "context")
  hook = callback
} } })
const tools = { veylith_status: {}, veylith_search: {}, skill: {} }
const user = text => ({ role: "user", content: [{ type: "text", text }] })
let checks = 0
function verify(messages, expected, allowed = tools, catalog = "<id>veylith</id>") {
  const system = [{ type: "text", text: catalog }]
  const event = { messages, system, tools: allowed }
  const original = JSON.stringify(messages)
  hook(event)
  hook(event)
  assert.equal(system.length, expected ? 2 : 1, original)
  assert.equal(JSON.stringify(messages), original)
  if (expected) assert.equal(system[1].text.includes("PRIVATE_MARKER"), false)
  checks++
}
for (const input of ["Tombol Simpan memanggil apa?", "Telusuri handler klik di profile.js",
  "Petakan semua chunk dari bundle minified tanpa manifest", "Trace JavaScript callers of onSave",
  "Use Veylith for this local task", "Which button click registers this event?",
  "Cari dynamic import di app.mjs", "Cek pemanggil fungsi di profile.cjs", "Map Vite chunks", "Trace TSX handlers", "Cari fungsi di App.vue", "Trace Svelte imports", "Petakan dependensi TypeScript"]) {
  verify([user(input+" PRIVATE_MARKER")], true)
}
for (const input of ["What is a JavaScript function?", "Write a JavaScript function", "Translate JS event handlers",
  "Rangkum rapat", "Trace HTML handlers without MCP", "Telusuri tombol klik tanpa Veylith",
  "Jangan pakai Veylith untuk klik tombol", "Don't use Veylith for JS chunks", "JS handlers, rg saja",
  "Tinjau fungsi Rust", "Help with a Python class", "Update README"]) {
  verify([user(input)], false)
}
const query = user("Trace JavaScript handlers")
verify([query, user("Summarize meeting notes")], false)
verify([query], false, {})
verify([query], false, tools, "unlisted")
verify([query, {role:"assistant",content:[{type:"tool-call",name:"skill",input:{id:"veylith"}}]}],false)
verify([query, {role:"assistant",content:[{type:"tool-call",name:"veylith_status"}]}],false)
verify([user("hello"),{role:"tool",content:query.content}],false)
verify([{role:"user",content:"Trace JavaScript callers"}],true)
console.log("PASS", checks, "native hook checks, including deduplication and hidden tools")
