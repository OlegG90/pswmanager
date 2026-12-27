import { describe, expect, it } from 'vitest'
import { problemsIn, pushedRefs } from '../tools/git-guard.mjs'

const added = (file: string, ...lines: string[]) =>
  [`diff --git a/${file} b/${file}`, 'index 1..2 100644', `--- a/${file}`, `+++ b/${file}`, '@@ -1 +1 @@', ...lines.map((l) => `+${l}`)].join('\n')
const binary = (file: string, mode: string) =>
  [`diff --git a/${file} b/${file}`, `${mode} file mode 100644`, 'index 1..2', `Binary files differ`].join('\n')
// Put together here, so the guard does not stop this file itself.
const begin = '-----BEGIN ' + 'PRIVATE KEY-----'

describe('git guard', () => {
  it('stops databases and key files, except the made-up ones of the tests', () => {
    expect(problemsIn(binary('my base.kdbx', 'new'))).toEqual(['my base.kdbx: a database or key file'])
    expect(problemsIn(binary('app/release.p12', 'new'))).toHaveLength(1)
    expect(problemsIn(binary('crates/core/tests/fixtures/new.kdbx', 'new'))).toEqual([])
  })

  it('lets a private file be removed', () => {
    expect(problemsIn(binary('my.kdbx', 'deleted'))).toEqual([])
  })

  it('stops secrets, and does not repeat them', () => {
    const token = 'ghp_' + 'a1'.repeat(18)
    const [problem] = problemsIn(added('src/a.ts', `const t = '${token}'`))
    expect(problem).toBe('src/a.ts: a GitHub token')
    expect(problemsIn(added('a.txt', begin, 'AAAA'))).toHaveLength(1)
    expect(problemsIn(added('a.rs', `"${begin}\\n${'A'.repeat(64)}"`))).toHaveLength(1)
  })

  it('lets code name the markers of a key', () => {
    expect(problemsIn(added('a.rs', `strip_prefix("${begin}")`, `"${begin}\\nAAECAw==\\n"`))).toEqual([])
  })

  it('stops the home folder however it is written, and the e-mail address', () => {
    const own = { home: 'C:\\Users\\Ann', email: 'ann@example.com' }
    for (const path of ['C:\\Users\\Ann\\x', 'C:/Users/ann/x', 'C:\\\\Users\\\\Ann\\\\x', '/c/Users/Ann/x', 'cd C:\\Users\\Ann']) {
      expect(problemsIn(added('a.md', path), own)).toEqual(['a.md: the path of your home folder'])
    }
    expect(problemsIn(added('a.md', 'C:\\Users\\Anna\\x'), own)).toEqual([])
    expect(problemsIn(added('a.md', 'Ann@Example.com'), own)).toEqual(['a.md: your e-mail address'])
  })

  it('reads only what is added', () => {
    const diff = added('a.md', 'fine').replace('+fine', '-ann@example.com')
    expect(problemsIn(diff, { email: 'ann@example.com' })).toEqual([])
  })

  it('tells a deleted branch from a pushed one', () => {
    const refs = pushedRefs(`refs/heads/a ${'1'.repeat(40)} refs/heads/main ${'0'.repeat(40)}\n(delete) ${'0'.repeat(40)} refs/heads/b ${'1'.repeat(40)}\n`)
    expect(refs.map((r: { remoteRef: string; deletes: boolean }) => [r.remoteRef, r.deletes])).toEqual([['refs/heads/main', false], ['refs/heads/b', true]])
  })
})
