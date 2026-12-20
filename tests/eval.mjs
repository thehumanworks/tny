// Paid, full-host evaluation. Never invoked by make or CI. Fixture and verifier
// sources are pinned to the last commit with both interfaces.
import { execFile, execFileSync } from 'node:child_process'
import { promisify } from 'node:util'
import { mkdtempSync, mkdirSync, readdirSync, existsSync, cpSync,
         readFileSync, writeFileSync, rmSync } from 'node:fs'
import { createServer } from 'node:http'
import { once } from 'node:events'
import { tmpdir } from 'node:os'
import { resolve } from 'node:path'
import { pipeline } from 'node:stream/promises'
import assert from 'node:assert/strict'

const [, , mode, path, candidate, selected, count = '1'] = process.argv
assert.ok(['--live', '--live-pair'].includes(mode) && path && process.env.OPENAI_API_KEY,
    'Usage: node --use-env-proxy tests/eval.mjs --live|--live-pair BINARY')
const model = 'gpt-6.2-sol'
const binary = resolve(path)
assert.ok(Number.isSafeInteger(+count) && +count >= 1 && +count <= 10)
const run = promisify(execFile)
const dir = mkdtempSync(tmpdir() + '/tny-eval-')
const suite = dir + '/tests/bench/harness_bench'
const revision = 'c06661b001a8f9f313ca97ecae01d9dbd9aa239a'
const archive = execFileSync('git', ['archive', revision, 'tests/bench/harness_bench'],
    { maxBuffer: 16 * 1024 * 1024 })
execFileSync('tar', ['xf', '-'], { cwd: dir, input: archive })

// Only the relay gets a credential. The agent and verifier inherit a fresh HOME.
let calls = 0
const relay = createServer(async (req, res) => {
    try {
        let body = ''
        req.setEncoding('utf8')
        for await (const chunk of req) body += chunk
        assert.equal(req.url, '/v1/responses')
        assert.equal(JSON.parse(body).model, model)
        assert.ok(++calls <= 12)
        const reply = await fetch('https://api.openai.com/v1/responses', {
            method: 'POST', body, redirect: 'error', signal: AbortSignal.timeout(180000),
            headers: { 'Content-Type': 'application/json',
                Authorization: 'Bearer ' + process.env.OPENAI_API_KEY },
        })
        res.writeHead(reply.status, { 'Content-Type': reply.headers.get('content-type') })
        await pipeline(reply.body, res)
    } catch {
        res.destroy()
    }
})
relay.listen(0, '127.0.0.1')
await once(relay, 'listening')

async function evaluate(task, profile) {
    const root = mkdtempSync(dir + '/run-')
    const cwd = root + '/workspace'
    const env = { PATH: process.env.PATH, HOME: root + '/home', TMPDIR: root, LANG: 'C.UTF-8' }
    mkdirSync(env.HOME)
    cpSync(task + '/repo', cwd, { recursive: true })
    const options = { cwd, env, timeout: 120000 }
    await run('git', ['init', '-q'], options)
    await run('git', ['add', '-A'], options)
    await run('git', ['-c', 'user.name=Benchmark', '-c', 'user.email=bench@example.invalid',
        'commit', '--allow-empty', '-qm', 'initial fixture'], options)
    if (existsSync(task + '/setup.sh')) await run('bash', [task + '/setup.sh'], options)
    const issuer = 'http://127.0.0.1:' + relay.address().port
    const agent = { ...env, OPENAI_API_KEY: 'fixture',
        OPENAI_BASE_URL: issuer + '/v1', TNY_OPENAI_OAUTH_ISSUER: issuer }
    if (profile !== 'final') agent.TNY_TOOLS = profile
    const { prompt } = JSON.parse(readFileSync(task + '/task.json'))
    calls = 0
    const start = performance.now()
    const executable = candidate && profile === 'final' ? resolve(candidate) : binary
    const response = await run(executable, ['--provider', 'openai', '--model', model, '--effort', 'low',
        '--max-steps', '12', 'ask', '--json', prompt], { cwd, env: agent, timeout: 300000 })
    const seconds = ((performance.now() - start) / 1000).toFixed(2)
    const result = JSON.parse(response.stdout)
    assert.equal(result.model, model)
    assert.equal(result.usage.requests, calls)
    assert.ok(result.tool_calls.every(t => t.name === (profile === 'all' ? 'run_code' : 'terminal')))
    writeFileSync(root + '/final', result.output)
    const check = await run('bash', [task + '/verify.sh', cwd, root + '/final'],
        { ...options, cwd: task }).catch(e => e)
    if (check.code && (check.code === 124 || check.signal || !check.stdout && !check.stderr ||
        /^error:/m.test(check.stdout + check.stderr))) throw check
    if (check.code) {
        const log = root + '/verify.log'
        console.error(task.split('/').at(-1), profile, check.stdout || check.stderr,
            existsSync(log) ? readFileSync(log, 'utf8').slice(-600) : '')
    }
    const u = result.usage
    console.log([task.split('/').at(-1), profile, check.code ? 0 : 1, u.input_tokens,
        u.cached_input_tokens, u.output_tokens, calls, seconds].join(','))
}
try {
    console.log('task,profile,passed,input,cached,output,requests,seconds')
    const tasks = readdirSync(suite + '/tasks-heldout').filter(n => !n.startsWith('.')).sort().map(n => 'tasks-heldout/' + n)
    for (const name of ['c-segfault', 'bigfile-fix', 'rename-refactor', 'log-triage',
        'feature-ledger', 'workflow-dag']) tasks.push('tasks/' + name)
    const cases = tasks.filter(t => !selected || t.split('/').at(-1) === selected)
    assert.ok(cases.length)
    for (let round = 0; round < +count; ++round) {
        for (const [i, task] of cases.entries()) {
            const arms = mode === '--live' ? ['final'] : [candidate ? 'final' : 'shell', 'all']
            if ((round + i) % 2) arms.reverse()
            for (const arm of arms) await evaluate(suite + '/' + task, arm)
        }
    }
} finally {
    relay.close()
    rmSync(dir, { force: true, recursive: true })
}
