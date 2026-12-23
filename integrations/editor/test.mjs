// Offline integration test. The host below supplies VS Code's document methods
// and records diagnostics. Both the extension and the CLI use the real binary.
import assert from 'node:assert/strict'
import {spawnSync} from 'node:child_process'
import {mkdtempSync, readFileSync, rmSync, writeFileSync} from 'node:fs'
import {tmpdir} from 'node:os'
import {join, resolve} from 'node:path'
import {fileURLToPath} from 'node:url'
import {documents, generate, here, registry} from './generate.mjs'
import {attach, check} from './extension.cjs'

const binary = process.argv[2] ? resolve(process.argv[2]) : 'tny-ui'
const read = path => JSON.parse(readFileSync(here(path), 'utf8'))
const components = registry(binary)
const {contributes} = read('package.json')
const [language] = contributes.languages
assert.deepEqual(language.filenamePatterns, ['*.tny.md'])
assert.equal(contributes.grammars[0].language, language.id)
assert.equal(read(contributes.grammars[0].path).scopeName, contributes.grammars[0].scopeName)
assert.ok(read(language.configuration).brackets)
assert.equal(contributes.snippets[0].language, language.id)
for (const [file, data] of Object.entries(generate(components))) {
  assert.deepEqual(read(file), data, 'Regenerate ' + file + ' with generate.mjs')
}

function cli(path, input, status) {
  const run = spawnSync(binary, ['check', '--json', path], {input, encoding: 'utf8'})
  assert.equal(run.status, status, run.stderr || run.stdout || String(run.error))
  assert.equal(run.stderr, '')
  assert.equal(run.stdout.trim().split('\n').length, 1)
  const result = JSON.parse(run.stdout)
  assert.equal(result.file, path)
  assert.equal(result.ok, !status)
  return result
}

const cases = [
  ['build', 'value="75"', 'value="125"', 'T107'],
  ['cover', 'alt="Sunset over a lake"', '', 'T102'],
  ['print', 'for="rush"', 'for="copies"', 'T115'],
  ['submit', 'action="submit"', 'action="run"', 'T108']
]

const expected = new Map()
const temporary = mkdtempSync(join(tmpdir(), 'tny-editor-'))
try {
  for (const [name, from, to, code] of cases) {
    const filename = name + '.tny.md'
    const goodFile = fileURLToPath(documents(filename))
    const good = readFileSync(goodFile, 'utf8')
    const broken = good.replace(from, to)
    assert.notEqual(broken, good)
    const badFile = join(temporary, 'broken ' + filename)
    writeFileSync(badFile, broken)
    for (const [file, input, status] of [[goodFile, good, 0], [badFile, broken, 1]]) {
      const report = cli(file, undefined, status)
      assert.deepEqual(cli('-', input, status), {...report, file: '-'})
      if (status) assert.equal(report.code, code)
      expected.set(input, report)
    }
  }
  const unicode = '---\r\ntny: 1\r\n---\r\n🎨é <button bad="x">X</button>'
  const bad = cli('-', unicode, 1)
  assert.equal(bad.column, 12)
  expected.set(unicode, bad)
  const code = '---\ntny: 1\n---\n````md\n```\n<script>test()</script>\n````'
  expected.set(code, cli('-', code, 0))
  const indented = '---\ntny: 1\n---\n<form id="f">\n\n\t<input id="name" label="Name" required/>\n</form>'
  expected.set(indented, cli('-', indented, 0))
  const ambiguous = '---\ntny: 1\n---\n# Example\n\t<button action="submit">OK</button>'
  const blocked = cli('-', ambiguous, 1)
  assert.equal(blocked.code, 'T109')
  expected.set(ambiguous, blocked)
  const missing = await new Promise(done => check(join(temporary, 'missing'), code, done))
  assert.equal(missing.code, 'checker')
} finally {
  rmSync(temporary, {recursive: true, force: true})
}

const docs = [...expected.keys()].map((source, i) => {
  const lines = source.split(/\r?\n/)
  return {
    uri: 'untitled:' + i, languageId: language.id, version: 1, lineCount: lines.length,
    positionAt: offset => offset,
    getText: range => source.slice(...range.args),
    lineAt: n => ({text: lines[n]}),
    source
  }
})
const published = new Map()
const subscriptions = []
let changed, closed, finish
const ready = new Promise(done => { finish = done })
const host = {
  workspace: {
    isTrusted: true, textDocuments: docs,
    onDidOpenTextDocument: () => {},
    onDidChangeTextDocument: cb => { changed = cb },
    onDidCloseTextDocument: cb => { closed = cb }
  },
  languages: {
    createDiagnosticCollection: () => ({
      delete: uri => published.delete(uri),
      set(uri, issues) {
        published.set(uri, issues)
        if (published.size === docs.length) finish()
      }
    })
  },
  DiagnosticSeverity: {Error: 0},
  Range: class {constructor(...args) { this.args = args }},
  Diagnostic: class {constructor(range, message) { Object.assign(this, {range, message}) }}
}
attach(host, {subscriptions}, binary)
docs[0].version++
changed({document: docs[0]})
const deadline = setTimeout(() => { throw new Error('Diagnostics timed out') }, 15000)
await ready
clearTimeout(deadline)
for (const doc of docs) {
  const report = expected.get(doc.source)
  const issues = published.get(doc.uri)
  if (report.ok) {
    assert.deepEqual(issues, [])
    continue
  }
  assert.equal(issues.length, 1)
  const [issue] = issues
  assert.equal(issue.code, report.code)
  assert.equal(issue.message, report.message)
  const line = report.line - 1
  const column = [...doc.lineAt(line).text].slice(0, report.column - 1).join('').length
  assert.deepEqual(issue.range.args.slice(0, 2), [line, column])
  if (doc.source.includes('🎨')) assert.equal(column, 12)
}
closed(docs[1])
assert(!published.has(docs[1].uri))
for (const subscription of subscriptions) subscription?.dispose?.()
console.log('Editor and CLI agree on four valid and four broken files, Unicode and fenced code')
if (process.argv.includes('--textmate')) await import('./textmate.mjs')
