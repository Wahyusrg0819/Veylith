// OpenCode Rune server plugin. No file reads, subprocesses or persistent state.
const optOut = /\b(?:tanpa|jangan|ga[k]? usah|ngga[k]? usah|tidak (?:perlu|usah)|lewati|nonaktifkan|skip|without|avoid|disable|do not|don['’]t|no)\b.{0,60}\b(?:veylith|mcp|tools?|indeks\w*|index\w*)\b|\b(?:veylith|mcp)\s+(?:off|disabled|nonaktif)\b|\b(?:rg|ripgrep)\s+(?:only|saja|aja)\b/i
const source = /\b(?:html?|javascript|typescript|[cm]?js|[cm]?ts|jsx|tsx|vue|svelte|dom|webpack|rollup|vite|turbopack|next\.js|nuxt|sveltekit|esbuild)\b/i
const structure = /\b(?:handlers?|listeners?|events?|tombol|buttons?|clicks?|klik|selectors?|functions?|fungsi|call(?:s|ers?|ed)?|(?:mem|m|dip|p|pem)anggil\w*|symbols?|simbol|imports?|exports?|dependencies|dependensi|routes?|komponen|components?|bundles?|chunks?|minified|alur|struktur(?:nya)?|trace|telusuri|petakan|mapping|index\w*|indeks\w*)\b/i
const button = /\b(?:tombol|buttons?)\b/i
const flow = /\b(?:diklik|klik|click\w*|handlers?|fungsi|function|events?|(?:mem|m|dip|p|pem)anggil\w*)\b/i
const bundle = /\b(?:chunks?|bundles?)\b/i
const mapping = /\b(?:mapping|map|petakan|manifest|minified|lazy|imports?|dependensi|dependencies)\b/i
const otherTask = /^(?:tolong |please )?(?:terjemahkan|translate|buatkan|create|write|apa itu|what is|jelaskan konsep)\b/i
const request = /\b(?:pakai|gunakan|use|using|via|dengan)\s+veylith\b/i

function relevant(text) {
  const prompt = text.replace(/\s+/g, " ").trim()
  if (optOut.test(prompt)) return false
  if (request.test(prompt)) return true
  if (otherTask.test(prompt)) return false
  return (source.test(prompt) && structure.test(prompt)) || (button.test(prompt) && flow.test(prompt)) ||
    (bundle.test(prompt) && mapping.test(prompt)) || /\b(?:onclick|addeventlistener|dynamic import)\b/i.test(prompt)
}

const hint = "Veylith workspace routing. For a local HTML, JS, TS, JSX, TSX or Vue/Svelte script structure request, load skill(id=\"veylith\") if needed, then call veylith_status first for this workspace. On 0.3 prefer kind auto and compact contexts. Respect opt-outs, agent permissions and project file limits. Index only an approved scope. Never execute source. Skip unrelated tasks."

export default {
  id: "veylith",
  async setup(ctx) {
    await ctx.session.hook("context", ({ messages, system, tools }) => {
      if (!tools?.veylith_status || !tools.veylith_search || !tools.skill) return
      // Respect Rune's skill visibility and project overrides. Never elevate workspace text to system instructions.
      if (!system.some(part => part.text?.includes("<id>veylith</id>"))) return
      const index = messages.findLastIndex(message => message.role === "user")
      if (index < 0 || system.some(part => part.text === hint)) return
      const content = messages[index].content
      const text = typeof content === "string" ? content : (content ?? [])
        .filter(part => part.type === "text" && typeof part.text === "string")
        .map(part => part.text).join(" ")
      if (!relevant(text)) return
      // Stop prompting after the first relevant tool call for this user turn.
      const started = messages.slice(index + 1).some(message => message.role === "assistant" &&
        Array.isArray(message.content) && message.content.some(part => part.type === "tool-call" &&
          (part.name?.startsWith("veylith_") || (part.name === "skill" && part.input?.id === "veylith"))))
      if (!started) system.push({ type: "text", text: hint })
    })
  },
}
