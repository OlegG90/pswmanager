// Runs before Claude Code edits a file: SyncKit is changed only in its own
// repository, in a session started there (AGENTS.md, SyncKit). The deny rules in
// settings.json are relative to the folder a session works in, so from a worktree
// they miss SyncKit's checkout; here its place is worked out from the main one.
import { homedir } from 'node:os'
import { dirname, resolve } from 'node:path'

let input = ''
for await (const chunk of process.stdin) input += chunk
const { cwd, tool_input: tool = {} } = JSON.parse(input)

const plain = (path) => path.replaceAll('\\', '/').toLowerCase()
const edited = tool.file_path ?? tool.notebook_path
if (edited) {
  const path = plain(resolve(cwd, edited))
  const project = resolve(import.meta.dirname, '../..').replace(/[\\/]\.claude[\\/]worktrees[\\/].*$/, '')
  const checkout = `${plain(resolve(dirname(project), 'SyncKit'))}/`
  const cargo = `${plain(process.env.CARGO_HOME ?? resolve(homedir(), '.cargo'))}/git/checkouts/synckit-`
  if (path.startsWith(checkout) || path.startsWith(cargo)) {
    console.error('SyncKit is changed only in its own repository. Work around it here (SYNCKIT-CANDIDATE) and draft an issue with the synckit-steward agent.')
    process.exit(2)
  }
}
