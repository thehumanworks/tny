'use strict'

const {execFile} = require('node:child_process')
const {dirname} = require('node:path')

// Use the local CLI for unsaved buffers too. Never pass a document path,
// document content, or a workspace setting as the command to launch.
function check(executable, text, done) {
  const child = execFile(executable, ['check', '--json', '-'], {
    cwd: dirname(process.execPath),
    timeout: 5000,
    maxBuffer: 8192,
    windowsHide: true,
  }, (error, output) => {
    let result
    try {
      result = JSON.parse(output)
    } catch {
      // A missing or incompatible checker may have produced no JSON.
    }
    if (!error && result?.ok === true) return done(null)
    if (error?.code === 1 && result?.ok === false &&
        Number.isInteger(result.line) && result.line > 0 &&
        Number.isInteger(result.column) && result.column > 0 &&
        typeof result.code === 'string' && typeof result.message === 'string') {
      return done(result)
    }
    done({
      line: 1, column: 1, code: 'checker',
      message: 'Check failed. Install tny-ui with the check command on PATH and reload the window.'
    })
  })
  // On a missing binary or timeout, execFile reports the failure above.
  child.stdin?.on('error', () => {})
  child.stdin?.end(text)
  return child
}

function diagnostic(vscode, document, issue) {
  const line = Math.min(issue.line - 1, document.lineCount - 1)
  const text = document.lineAt(line).text.slice(0, 16385)
  // Compiler columns count Unicode scalars. VS Code positions count UTF-16 units.
  const chars = [...text]
  const column = chars.slice(0, issue.column - 1).join('').length
  const end = column + (chars[issue.column - 1]?.length ?? 0)
  const range = new vscode.Range(line, column, line, end)
  const d = new vscode.Diagnostic(range, issue.message, vscode.DiagnosticSeverity.Error)
  d.source = 'tny-ui'
  d.code = issue.code
  return d
}

function attach(vscode, context, executable = 'tny-ui') {
  const {workspace} = vscode
  if (!workspace.isTrusted) return
  const diagnostics = vscode.languages.createDiagnosticCollection('tny-ui')
  const jobs = new Map()
  function stop(doc) {
    const job = jobs.get(doc)
    if (!job) return
    jobs.delete(doc)
    clearTimeout(job.timer)
    job.child?.kill()
  }
  function update(doc) {
    stop(doc)
    if (doc.languageId !== 'tny-markdown' || doc.isClosed) return
    const job = {version: doc.version}
    jobs.set(doc, job)
    job.timer = setTimeout(() => {
      // A prefix longer than the byte budget is enough to report overflow.
      const prefix = new vscode.Range(doc.positionAt(0), doc.positionAt(16385))
      job.child = check(executable, doc.getText(prefix), issue => {
        if (jobs.get(doc) !== job) return
        jobs.delete(doc)
        if (!doc.isClosed && doc.version === job.version) {
          diagnostics.set(doc.uri, issue ? [diagnostic(vscode, doc, issue)] : [])
        }
      })
    }, 200)
  }
  context.subscriptions.push(
    diagnostics,
    workspace.onDidOpenTextDocument(update),
    workspace.onDidChangeTextDocument(({document}) => update(document)),
    workspace.onDidCloseTextDocument(doc => {
      stop(doc)
      diagnostics.delete(doc.uri)
    }),
    {dispose: () => { for (const doc of jobs.keys()) stop(doc) }}
  )
  workspace.textDocuments.forEach(update)
}

exports.activate = context => attach(require('vscode'), context)
exports.attach = attach
exports.check = check
exports.diagnostic = diagnostic
