// What git's hooks in .githooks run before a commit and a push: the repository
// is public and changes reach `main` through pull requests only, so both are
// refused here, before anything leaves the PC. Turned on once per clone with
// `git config core.hooksPath .githooks`.
import { execFileSync } from 'node:child_process'
import { homedir } from 'node:os'
import { pathToFileURL } from 'node:url'

const fixtures = 'crates/core/tests/fixtures/'
const privateFile = /\.(kdbx|kdbx\.bak|pswm-tmp|keyx|p12|pfx|jks|keystore|pem)$/i

// Kinds of secrets with a shape of their own. A private key counts as a line of
// its own or with a real key's length after it: the code names the markers.
const secrets = [
  ['a private key', /^\s*-----BEGIN [A-Z ]*PRIVATE KEY-----\s*$|-----BEGIN [A-Z ]*PRIVATE KEY-----(\\n|\s)*[A-Za-z0-9+/]{40}/],
  ['a GitHub token', /\b(gh[pousr]_[A-Za-z0-9]{30}|github_pat_[A-Za-z0-9_]{30})/],
  ['a Google client secret', /\bGOCSPX-[A-Za-z0-9_-]{20}/],
  ['a Google API key', /\bAIza[A-Za-z0-9_-]{35}/],
  ['an AWS key', /\bAKIA[A-Z0-9]{16}\b/],
]

/** What must not be published in a diff made with `-U0`; the texts name the file, never the data. */
export function problemsIn(diff, { home = '', email = '' } = {}) {
  const found = new Set()
  // Without the drive, which Git Bash writes as /c. The name must end there: Ann is not Anna.
  const ownHome = home.replaceAll('\\', '/').replace(/^[a-z]:/i, '').toLowerCase()
  const namesHome = (text) => ownHome && `${text.replace(/\\+/g, '/')} `.split(ownHome).slice(1).some((rest) => /^[^\w.-]/.test(rest))
  const ownEmail = email.toLowerCase()
  let file = ''
  let inHeader = false
  for (const line of diff.split('\n')) {
    if (line.startsWith('diff --git ')) {
      inHeader = true
      // Binary files have no `+++` line, so the name is taken from here.
      file = line.slice(line.lastIndexOf(' b/') + 3).replace(/"?\r?$/, '')
    } else if (inHeader && line.startsWith('deleted file mode')) {
      file = ''
    } else if (inHeader && line.startsWith('index ')) {
      // Comes after `deleted file mode`, so a removed file is let through.
      if (privateFile.test(file) && !file.startsWith(fixtures)) found.add(`${file}: a database or key file`)
    } else if (line.startsWith('@@')) {
      inHeader = false
    } else if (!inHeader && line.startsWith('+')) {
      const text = line.slice(1)
      for (const [name, shape] of secrets) if (shape.test(text)) found.add(`${file}: ${name}`)
      const plain = text.toLowerCase()
      if (namesHome(plain)) found.add(`${file}: the path of your home folder`)
      if (ownEmail && plain.includes(ownEmail)) found.add(`${file}: your e-mail address`)
    }
  }
  return [...found]
}

/** The lines git gives `pre-push`: `<local ref> <local sha> <remote ref> <remote sha>`. */
export function pushedRefs(input) {
  return input.split('\n').filter(Boolean).map((line) => {
    const [, sha, remoteRef] = line.trim().split(' ')
    return { sha, remoteRef, deletes: /^0+$/.test(sha) }
  })
}

function git(...args) {
  return execFileSync('git', args, { encoding: 'utf8', maxBuffer: 1 << 30 })
}

function setting(name) {
  try {
    return git('config', '--get', name).trim()
  } catch {
    return '' // not set
  }
}

const diffOptions = ['-U0', '--no-color', '--no-ext-diff', '--no-textconv', '--no-renames', '--src-prefix=a/', '--dst-prefix=b/']

function beforeCommit() {
  const problems = git('branch', '--show-current').trim() === 'main' ? ['main takes changes from pull requests only: commit on a branch'] : []
  return [...problems, ...scan(git('-c', 'core.quotePath=false', 'diff', '--cached', ...diffOptions))]
}

async function beforePush() {
  let input = ''
  for await (const chunk of process.stdin) input += chunk
  const problems = []
  for (const { sha, remoteRef, deletes } of pushedRefs(input)) {
    if (remoteRef === 'refs/heads/main') problems.push('main takes changes from pull requests only: push a branch')
    // Every commit is read, not the sum of them: what a later one removes is published too.
    // Of a merge, only what was changed by hand in it (`remerge`).
    if (!deletes) problems.push(...scan(git('-c', 'core.quotePath=false', 'log', '-p', '--diff-merges=remerge', '--format=', ...diffOptions, sha, '--not', '--remotes')))
  }
  return problems
}

function scan(diff) {
  return problemsIn(diff, { home: homedir(), email: setting('user.email') })
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const problems = process.argv[2] === 'push' ? await beforePush() : beforeCommit()
  if (problems.length) {
    console.error(`Stopped by tools/git-guard.mjs:\n${problems.map((p) => `  - ${p}`).join('\n')}`)
    process.exit(1)
  }
}
