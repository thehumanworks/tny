// A real loopback callback and signed ID tokens, with no account or network access.
import assert from 'node:assert/strict'
import { execFile, spawn } from 'node:child_process'
import { createHash, generateKeyPairSync, sign } from 'node:crypto'
import { once } from 'node:events'
import { existsSync, mkdtempSync, readFileSync, renameSync, rmSync, statSync, writeFileSync } from 'node:fs'
import { createServer } from 'node:http'
import { tmpdir } from 'node:os'
import { resolve } from 'node:path'
import { isDeepStrictEqual, promisify } from 'node:util'

const binary = resolve(process.argv[2], 'tny')
const home = mkdtempSync(tmpdir() + '/tny-signin-')
const { privateKey, publicKey } = generateKeyPairSync('rsa', { modulusLength: 2048 })
const jwk = { ...publicKey.export({ format: 'jwk' }), kid: 'signing', alg: 'RS256' }
const json = JSON.stringify
const b64 = obj => Buffer.from(json(obj)).toString('base64url')
const resource = 'https://api.openai.com/v1'
const email = 'user+workspace@example.org'
const workspaceDenied = '3p_login_workspace_scope_denied'
const scope = 'openid profile email offline_access resource.invoke chatgpt.tokens.use.direct'
let pending, fault, host, refreshes = 0, exchanges = 0, revoked, turns = 0, interactive = false
let client = 'oaiapp_test', expected = 'fixture-access'
let catalogs = 0, activeRequests = 0, previousInput = []
let cacheTurns
const resumeRoutes = []
let interactiveKey
const terminalArguments = '{ "command" : "printf visible" }'
const terminalCall = { type: 'function_call', name: 'terminal', call_id: 'tui', arguments: terminalArguments }
let releaseTurn
const switched = new Promise(resolve => { releaseTurn = resolve })
function jwt() {
    const header = b64({ alg: 'RS256', kid: jwk.kid })
    const payload = b64({
        iss: fault === 'issuer' ? 'https://wrong.invalid' : issuer,
        aud: [fault === 'audience' ? 'another' : client],
        sub: fault === 'subject' ? 'other' : 'subject', email,
        exp: Math.floor(Date.now()/1000) + (fault === 'expired' ? -60 : 600),
        nonce: fault === 'nonce' ? 'wrong' : pending.nonce,
    })
    const data = header + '.' + payload
    const signature = sign('RSA-SHA256', Buffer.from(data), privateKey)
    if (fault === 'signature') signature[0] ^= 1
    return data + '.' + signature.toString('base64url')
}

const server = createServer(async (req, res) => {
    let body = ''
    for await (const chunk of req) body += chunk
    if (req.url === '/v1/models') {
        assert.equal(req.method, 'GET')
        assert.equal(req.headers.authorization, 'Bearer ' + expected)
        assert.equal(body, '')
        ++catalogs
        const personal = client === 'oaiapp_personal'
        return res.end(json({ models: [
            { slug: 'hidden-model', display_name: 'Internal model', visibility: 'hide' },
            { slug: personal ? 'second-model' : 'gpt-6.3-astra', visibility: 'list',
                display_name: personal ? 'Second account pick' : 'Plan pick',
                supported_reasoning_levels: [{effort: 'low'}, {effort: 'high'}] },
            { slug: 'newer-but-second', visibility: 'list', created: 1000 },
        ] }))
    }
    if (req.url === '/v1/responses') {
        const request = JSON.parse(body)
        const key = request.prompt_cache_key
        assert.match(key, /^tny-[a-f0-9]{32}$/)
        const apiKey = req.headers.authorization === 'Bearer fixture-user-key'
        assert.equal(req.headers['session-id'], apiKey ? undefined : key)
        const thread = req.headers['thread-id']
        assert.equal(thread, apiKey ? undefined : request.instructions.match(/^Session (\w+)/)[1])
        if (request.input.at(-1).content === 'resume check')
            resumeRoutes.push({ key, thread })
        if (cacheTurns) {
            assert.equal(req.headers.authorization, 'Bearer ' + expected)
            const turn = cacheTurns.length
            const details = [
                { cached_tokens: 0, cache_write_tokens: 1500 },
                { cached_tokens: 1500, cache_write_tokens: 300 },
                { cached_tokens: 0, cache_write_tokens: 0 },
                {},
            ][turn]
            const item = request.input.at(-1).content === 'run terminal' ? terminalCall
                : { type: 'message', content: [{ type: 'output_text', text: 'reply-' + turn }] }
            const response = { status: 'completed', output: [
                { type: 'reasoning', encrypted_content: 'opaque-' + turn, summary: [] },
                item,
            ], usage: { input_tokens: 2000, output_tokens: 10, input_tokens_details: details } }
            cacheTurns.push({ request, session: req.headers['session-id'], thread, output: response.output })
            res.writeHead(200, { 'Content-Type': 'text/event-stream' })
            return res.end('data: ' + json({ type: 'response.completed', response }) + '\n\n')
        }
        // Hold the first turn open until the account changes. Its tool follow-up
        // and the already queued turn must use the original registration.
        if (interactive) await switched
        assert.equal(req.headers.authorization, 'Bearer ' + (interactive ? 'rotated-access' : expected))
        if (interactive && ++activeRequests === 3)
            assert.equal(request.input.findLast(m => m.role === 'user').content, 'queued turn')
        assert.equal(request.model, interactive ? 'gpt-6.3-astra' : 'gpt-6.2-sol')
        assert.equal(request.input[0].role, 'developer')
        assert.match(request.input[0].content, /You are Tiny/)
        assert.match(request.instructions, /tny context ~/)
        if (interactive) {
            interactiveKey ??= key
            assert.equal(key, interactiveKey)
            assert.deepEqual(request.reasoning, {effort: 'high', summary: 'auto'})
            assert.deepEqual(request.input.slice(0, previousInput.length), previousInput)
            if (activeRequests > 1)
                assert.equal(request.input.find(m => m.type === 'function_call').arguments, terminalArguments)
            previousInput = request.input
        }
        assert.deepEqual(request.tools.map(tool => tool.name), ['terminal'])
        assert.equal(request.store, false)
        ++turns
        const event = interactive && !request.input.some(x => x.type === 'function_call_output')
            ? { type: 'response.output_item.done', output_index: 0, item: terminalCall }
            : { type: 'response.output_text.delta', delta: interactive ? 'answer\u001b[2Jok' : 'done' }
        const done = { type: 'response.completed', response: { status: 'completed' } }
        if (interactive) {
            // The tool turn spans two requests. A cache write is only a hit on a later read.
            const [input_tokens, output_tokens, cached_tokens, cache_write_tokens] = [
                [7100, 200, 0, 7000], [7321, 459, 7000, 250], [7730, 50, 7250, 350],
            ][activeRequests - 1]
            done.response.usage = { input_tokens, output_tokens,
                input_tokens_details: { cached_tokens, cache_write_tokens } }
        }
        res.writeHead(200, { 'Content-Type': 'text/event-stream' })
        return res.end([event, done].map(e => 'data: ' + json(e) + '\n\n').join(''))
    }
    assert.equal(req.headers.authorization, undefined)
    if (req.url === '/.well-known/jwks.json') return res.end(json({ keys: [jwk] }))
    assert.equal(req.method, 'POST')
    assert.match(req.headers['content-type'], /^application\/x-www-form-urlencoded/)
    const form = Object.fromEntries(new URLSearchParams(body))
    assert.equal(form.client_id, client)
    if (req.url === '/api/accounts/oauth/revoke') {
        assert.equal(form.token_type_hint, 'refresh_token')
        if (fault === 'unavailable') res.statusCode = 503
        revoked = form.token
        return res.end()
    }
    assert.equal(req.url, '/api/accounts/oauth/token')
    assert.equal(form.resource, resource)
    if (form.grant_type === 'refresh_token') {
        ++refreshes
        assert.equal(form.refresh_token, 'fixture-refresh')
        assert.equal(form.scope, undefined)
        if (fault === 'invalid_grant') {
            res.writeHead(400)
            return res.end(json({ error: 'invalid_grant', error_description: 'fixture-secret' }))
        }
        return res.end(json({ access_token: 'rotated-access', refresh_token: 'rotated-refresh', expires_in: 3600 }))
    }
    ++exchanges
    assert.equal(form.grant_type, 'authorization_code')
    assert.equal(form.code, 'fixture+code=')
    assert.equal(form.redirect_uri, pending.redirect_uri)
    assert.equal(createHash('sha256').update(form.code_verifier).digest('base64url'), pending.code_challenge)
    res.end(json({
        id_token: jwt(), scope: fault === 'scope' ? 'openid chatgpt.tokens.use.direct.extra' : scope,
        access_token: client === 'oaiapp_personal' ? 'fixture-personal' : 'fixture-access',
        refresh_token: 'fixture-refresh', token_type: 'Bearer', expires_in: 3600,
    }))
})
server.listen(0, '127.0.0.1')
await once(server, 'listening')
const port = server.address().port
const issuer = 'http://127.0.0.1:' + port
const env = {
    HOME: home, PATH: process.env.PATH, OPENAI_MODEL: 'gpt-6.2-sol',
    TNY_OPENAI_OAUTH_ISSUER: issuer, OPENAI_BASE_URL: issuer + '/v1',
}
const dir = home + '/.tny/auth/openai/loopback-' + port
const file = dir + '/accounts/default.json'
const saved = () => JSON.parse(readFileSync(file))
function expire() {
    // The interactive prompt can read the account again as soon as login prints.
    const next = file + '.expired'
    writeFileSync(next, json({ ...saved(), expires_at: '2000-01-01T00:00:00Z' }), { mode: 0o600 })
    renameSync(next, file)
}
const opts = { cwd: home, env, timeout: 15000 }
const run = (args, extra) => promisify(execFile)(binary, args, { ...opts, env: { ...env, ...extra } })
const ask = ['ask', '--ephemeral', 'check']
const noSecrets = text => assert.doesNotMatch(text, /fixture-|rotated-|fixture\+code|eyJhbGci/)

async function fourTurns(extra = {}) {
    cacheTurns = []
    const terminal = spawn('script', ['-qefc', 'exec "$TNY"', '/dev/null'], {
        ...opts, env: { ...env, ...extra, OPENAI_MODEL: 'gpt-6.3-astra',
            TERM: 'xterm-256color', TNY: binary, SHELL: process.env.SHELL || '/bin/sh' },
    })
    const closed = once(terminal, 'close')
    let screen = '', sent = 0
    for await (const chunk of terminal.stdout) {
        screen += chunk
        const ready = sent ? screen.split('2000 in 10 out').length > sent : screen.includes('@ files')
        if (!ready) continue
        if (sent < 4) terminal.stdin.write('question-' + sent + '\r')
        else if (sent === 4) terminal.stdin.end('/quit\r')
        ++sent
    }
    assert.equal((await closed)[0], 0, screen)
    assert.equal(cacheTurns.length, 4)
    const { input: initial, instructions: hints, ...policy } = cacheTurns[0].request
    assert.match(policy.prompt_cache_key, /^tny-[a-f0-9]{32}$/)
    assert.equal(policy.model, 'gpt-6.3-astra')
    assert.equal(policy.store, false)
    assert.equal(policy.stream, true)
    assert.equal(policy.previous_response_id, undefined)
    assert.equal(policy.prompt_cache_retention, undefined)
    assert.equal(policy.prompt_cache_options, undefined) // retain implicit history caching
    assert.equal(initial[0].role, 'developer')
    assert.match(initial[0].content, /You are Tiny/)
    assert.match(hints, /Display width/)
    for (const [i, { request }] of cacheTurns.entries()) {
        const { input, instructions, ...settings } = request
        assert.deepEqual(settings, policy)
        assert.match(instructions, /tny context ~/)
        assert.equal(input.at(-1).content, 'question-' + i)
        assert.doesNotMatch(json(input), /tny context ~|Display width/)
        if (i) {
            const previous = cacheTurns[i - 1].request.input
            assert.deepEqual(input.slice(0, previous.length), previous)
            assert.equal(input.at(-3).encrypted_content, 'opaque-' + (i - 1))
            assert.equal(input.at(-2).content, 'reply-' + (i - 1))
        }
    }
    assert.deepEqual(screen.match(/cache (?:n\/a|[\d.]+% hit [\d.]+% miss(?: · \d+ written)?)/g), [
        'cache 0% hit 100% miss · 1500 written',
        'cache 75% hit 25% miss · 300 written',
        'cache 0% hit 100% miss · 0 written',
        'cache n/a',
    ])
    cacheTurns = undefined
    return policy.prompt_cache_key
}

async function callback(url, returning, paste) {
    const start = new URL(url)
    assert.equal(start.origin + start.pathname, issuer + '/api/accounts/authorize')
    pending = Object.fromEntries(start.searchParams)
    assert.equal(pending.client_id, returning ? client : 'dynamic_agent_client')
    assert.equal(pending.agent_name_hint, returning ? undefined : 'tny')
    assert.equal(pending.login_hint, undefined)
    assert.equal(pending.id_token_hint, undefined)
    assert(!decodeURIComponent(url).includes(email))
    assert.equal(pending.resource, resource)
    assert.equal(pending.scope, scope)
    assert.equal(pending.code_challenge_method, 'S256')
    assert.match(pending.redirect_uri, /^http:\/\/127\.0\.0\.1:\d+\/auth\/callback$/)
    assert.match(pending.ext_agent_host_id, /^urn:uuid:[a-f0-9-]{36}$/)
    host ??= pending.ext_agent_host_id
    assert.equal(pending.ext_agent_host_id, host)
    const target = pending.redirect_uri + '?state=' + pending.state
    const id = fault === 'client' ? '&client_id=other' : returning ? '' : '&client_id=' + client
    let grant = fault === 'denied' ? '&error=access_denied' : '&code=fixture%2Bcode%3D' + id
    if (fault === 'workspace') grant += '&error=access_denied&error_code=' + workspaceDenied
    if (fault === 'direct') grant += '&error=' + workspaceDenied
    if (paste) {
        const redirect = target + grant
        const wrong = target + '&code=bad&client_id=' + client
        // The phone never connects to the SSH host. Only this attempt's exact URL works.
        for (const invalid of [
            wrong.replace('127.0.0.1', 'example.org'),
            wrong.replace(/:\d+\//, ':1/'),
            wrong.replace('/auth/callback', '/callback'),
            target + 'stale&error=access_denied',
            wrong + '&state=duplicate',
            wrong + '&code=another',
            wrong + '&extra=%GG',
        ]) paste.write(invalid + '\n')
        paste.write('  ' + redirect + '  \r\n')
        return
    }
    const get = async path => {
        const reply = await fetch(path, { signal: AbortSignal.timeout(3000) })
        noSecrets(await reply.text())
        return reply.status
    }
    assert.equal(await get(target), 400)
    assert.equal(await get(target + 'x&error=' + workspaceDenied), 400)
    assert.equal(await get(target + 'x&code=stray'), 400)
    assert.equal(await get(target + '&state=duplicate'), 400)
    assert.equal(await get(target + grant), 200)
}

async function login({ returning = false, error, name = returning ? 'default' : undefined, device = false } = {}) {
    fault = error
    const child = spawn(binary, ['login', device ? '--device' : '--no-browser', ...(name ? [name] : [])], opts)
    const done = once(child, 'close')
    let stdout = '', stderr = ''
    child.stderr.on('data', chunk => { stderr += chunk })
    let sent = false
    for await (const chunk of child.stdout) {
        stdout += chunk
        const link = stdout.match(/http:.*\n/)
        if (!sent && link) {
            sent = true
            await callback(link[0].trim(), returning, device && child.stdin)
        }
    }
    const [code] = await done
    noSecrets(stdout + stderr)
    assert(sent, stderr)
    if (device) assert.equal(stdout.match(/Invalid callback/g)?.length, 7)
    assert.equal(code, error ? 1 : 0, stderr)
    if (!error) assert.match(stdout, /Signed in with ChatGPT/)
    if (error === 'workspace' || error === 'direct') {
        assert.match(stderr, /3p_login_workspace_scope_denied/)
        assert.match(stderr, /workspace/i)
        if (returning) assert.match(stderr, /tny login/)
    }
    fault = undefined
}

// Project the loopback HTTP requests onto equality classes. TLC can compare
// entire history items, policies and routing IDs without storing their text.
async function cacheRoutes(file) {
    await login({ device: true })
    env.OPENAI_MODEL = 'gpt-6.3-astra'
    cacheTurns = []
    const values = [undefined]
    function id(value) {
        const index = values.findIndex(v => isDeepStrictEqual(v, value))
        return index >= 0 ? index : values.push(value) - 1
    }
    const routes = []
    const threads = []
    for (const policy of [1, 2]) {
        writeFileSync(home + '/AGENTS.md', 'Workspace policy ' + policy)
        for (const lane of [0, 1]) {
            // Start one thread with each credential, then switch on resume.
            for (const account of [lane === 0, lane !== 0]) {
                expected = account ? 'fixture-access' : 'fixture-user-key'
                const resume = threads[lane] ? ['--resume', threads[lane]] : []
                const extra = account ? {} : { OPENAI_API_KEY: expected }
                const prompt = threads[lane] ? 'turn ' + routes.length : 'run terminal'
                const reply = await run(['ask', '--json', ...resume, prompt], extra)
                const journal = JSON.parse(reply.stdout).session_id
                threads[lane] ??= journal
                const calls = cacheTurns.slice(routes.length)
                assert.equal(calls.length, prompt === 'run terminal' ? 2 : 1)
                let next = { role: 'user', content: prompt }
                for (const { request, session, thread, output } of calls) {
                    const [prefix, ...history] = request.input
                    const [reasoning, item] = output
                    const answer = item.type === 'message'
                        ? { role: 'assistant', content: item.content[0].text } : item
                    routes.push(`[policy |-> ${policy}, lane |-> ${lane}, login |-> ${account ? 'TRUE' : 'FALSE'},
                        journal |-> ${id(journal)}, prefix |-> ${id(prefix)}, tools |-> ${id(request.tools)},
                        key |-> ${id(request.prompt_cache_key)}, session |-> ${id(session)}, thread |-> ${id(thread)},
                        history |-> <<${history.map(id)}>>, prompt |-> ${id(next)},
                        reply |-> <<${id(reasoning)},${id(answer)}>>]`)
                    next = { type: 'function_call_output', call_id: item.call_id, output: 'exit: 0\nvisible' }
                }
            }
        }
    }
    writeFileSync(file, '---- MODULE Routes ----\nRequests == <<\n' + routes.join(',\n') + '\n>>\n====\n')
}

async function checkSignin() {
    await assert.rejects(run(['ask','no account yet']), /tny login/)
    assert.equal((await run(['sessions'])).stdout, '')
    for (const error of ['denied', 'signature', 'nonce', 'expired', 'issuer', 'audience']) {
        await login({ error })
        assert(!existsSync(file))
    }
    assert.equal(exchanges, 5)
    await login({ device: true, error: 'signature' })
    assert(!existsSync(file))
    await login({ device: true })
    assert.equal(statSync(file).mode & 0o777, 0o600)
    assert.equal(saved().client_id, client)
    const status = await run(['status'])
    assert.match(status.stdout, /ChatGPT \(default\)/)
    noSecrets(status.stdout + status.stderr)
    const before = saved(), count = exchanges
    const closedInput = spawn(binary, ['login', '--device'], opts)
    const cancelled = once(closedInput, 'close')
    closedInput.stdin.end()
    assert.equal((await cancelled)[0], 1)
    await login({ returning: true, error: 'workspace' })
    await login({ returning: true, device: true, error: 'denied' })
    // An unnamed login must not silently reuse a workspace-bound registration.
    await login({ device: true, error: 'denied' })
    await login({ error: 'denied' })
    await login({ name: 'personal', error: 'direct' })
    assert.equal(exchanges, count)
    assert.deepEqual(saved(), before)
    assert(!existsSync(dir + '/accounts/personal.json'))
    await login({ returning: true, error: 'client' })
    await login({ returning: true, device: true, error: 'client' })
    await login({ returning: true, error: 'subject' })
    assert.equal(saved().subject, 'subject')
    await login({ name: '--new', device: true, error: 'denied' })
    assert(!existsSync(dir + '/accounts/account-1.json'))
    assert.deepEqual(saved(), before)
    assert.match((await run(['status'])).stdout, /ChatGPT \(default\)/)
    await assert.rejects(run([...ask, '--base-url', issuer + '/custom']), /API key/)
    await assert.rejects(run([...ask, '--wire-api', 'chat']), /API key/)
    assert.equal(turns, 0)
    assert.equal((await run(ask)).stdout.trim(), 'done')
    const first = await run(['ask', '--json', 'resume check'])
    await run(['ask', '--resume', JSON.parse(first.stdout).session_id, 'resume check'])
    assert.equal(resumeRoutes.length, 2)
    assert.equal(resumeRoutes[0].thread, JSON.parse(first.stdout).session_id)
    assert.deepEqual(resumeRoutes[0], resumeRoutes[1])
    const loginKey = process.platform === 'linux' && await fourTurns()
    expected = 'fixture-user-key'
    if (loginKey) assert.equal(await fourTurns({ OPENAI_API_KEY: expected }), loginKey)
    await run(ask, { OPENAI_API_KEY: expected })
    expected = 'rotated-access'
    expire()
    await Promise.all([run(ask), run(ask)])
    assert.equal(refreshes, 1)
    assert.equal(saved().refresh_token, 'rotated-refresh')
    assert(saved().scopes.includes('chatgpt.tokens.use.direct'))

    await run(['logout'])
    assert.equal(revoked, 'rotated-refresh')
    assert.equal(saved().client_id, client)
    for (const field of ['id_token', 'access_token', 'refresh_token']) assert(!(field in saved()))

    // Start signed out. Drive /login, a real terminal call and return to the shell.
    if (process.platform === 'linux') {
        expected = 'fixture-access'
        interactive = true
        const pty = spawn('script', ['-qefc', 'exec "$TNY"', '/dev/null'],
            { ...opts, env: { ...env, TERM: 'xterm-256color', TNY: binary, SHELL: process.env.SHELL || '/bin/sh' } })
        const closed = once(pty, 'close')
        let screen = ''
        pty.stderr.on('data', chunk => { screen += chunk })
        let started = false
        let attempts = 0, signed = 0, picked = 0, abandoned, finished = false, resumed = false
        for await (const chunk of pty.stdout) {
            screen += chunk
            // Wait for raw mode. Enter sends CR; LF is now Ctrl-J (newline).
            if (!started && screen.includes('@ files')) {
                started = true
                pty.stdin.write('/help\r/logi\rdefault\r')
            }
            // Login prints success before the editor re-enters raw mode.
            // Sending CR earlier can turn it into a newline in the draft.
            const editorReady = screen.lastIndexOf('\x1b[?2004h') > screen.lastIndexOf('Signed in with ChatGPT')
            if (editorReady && (screen.match(/Signed in with ChatGPT/g)?.length ?? 0) > signed) {
                if (++signed === 1) {
                    expire()
                    expected = 'rotated-access'
                    pty.stdin.write('/status\r/model\r')
                } else if (signed === 2) {
                    expected = 'fixture-personal'
                    releaseTurn()
                } else pty.stdin.write('/login default\r')
            }
            if (picked === 0 && screen.includes('Plan pick')) {
                ++picked
                pty.stdin.write('\r/effort high\rcheck\r/queue queued turn\r/login\r\r')
            }
            if (!resumed && screen.split('answer?[2Jok').length === 3) {
                resumed = true
                pty.stdin.write('/sessions\r/new\r/resume last\r/model\r')
            }
            if (picked === 1 && screen.includes('Second account pick')) {
                ++picked
                pty.stdin.write('\x15/login --device account-1\r')
            }
            if (!finished && screen.includes('tny: ChatGPT denied workspace access')) {
                finished = true
                pty.stdin.end('/status\r/quit\r')
            }
            const link = screen.match(/http:.*\r?\n/g)?.[attempts]
            if (!link) continue
            if (++attempts === 2) {
                client = 'oaiapp_personal'
                await callback(link.trim(), false)
            } else if (attempts === 4) {
                // OpenAI can show a workspace denial without any callback.
                abandoned = Object.fromEntries(new URL(link.trim()).searchParams)
                assert.equal(abandoned.client_id, 'oaiapp_test')
                pty.stdin.write('+\r')
            } else if (attempts === 5) {
                fault = 'workspace'
                await callback(link.trim(), false)
                fault = undefined
                for (const key of ['state', 'nonce', 'code_challenge'])
                    assert.notEqual(pending[key], abandoned[key])
            } else await callback(link.trim(), true, pty.stdin)
        }
        assert.equal((await closed)[0], 0, screen)
        assert.doesNotMatch(screen, /\x1b\[\?(?:47|1047|1049)[hl]|\x1b\[[23]J/)
        assert.equal(attempts, 5)
        assert.equal(signed, 3)
        assert.equal(catalogs, 2)
        assert.equal(activeRequests, 3)
        assert.match(screen, /14421 in 659 out · cache 48\.5% hit 51\.5% miss · 7250 written/)
        assert.match(screen, /7730 in 50 out · cache 93\.8% hit 6\.2% miss/)
        assert.equal(refreshes, 2)
        assert.doesNotMatch(screen, /Internal model|hidden-model|login_hint|id_token_hint/)
        assert.match(screen, /› gpt-6\.3-astra  ·  Plan pick/)
        assert.match(screen, /› second-model  ·  Second account pick/)
        assert.match(screen, /Enter for a new ChatGPT account or workspace/)
        assert.match(screen, /Type \+ here/)
        assert.match(screen, /3p_login_workspace_scope_denied/)
        assert.match(screen, /ChatGPT \(account-1\)/)
        assert.equal(JSON.parse(readFileSync(dir + '/accounts/account-1.json')).client_id, client)
        assert(!existsSync(dir + '/accounts/account-2.json'))
        assert.match((await run(['status'])).stdout, /ChatGPT \(account-1\)/)
        await run(['logout', '--forget'])
        client = 'oaiapp_test'
        assert.equal(saved().client_id, client)
        assert.match(screen, /Continue with ChatGPT/)
        assert.match(screen, /Paste the full callback URL/)
        assert.doesNotMatch(screen, /code=fixture|state=duplicate|code=another/)
        assert.match(screen, /\/sessions\r?\n/) // echo restored after the paste
        assert.match(screen, /Signed in with ChatGPT/)
        assert.match(screen, /[a-f0-9]{16}  \|  /)
        assert.match(screen, /tny  \|  gpt-6\.2-sol  \|  ChatGPT \(default\)/)
        assert.match(screen, /\$ printf visible/)
        assert.match(screen, /answer\?\[2Jok/)
        assert.match(screen, /\x1b\[\?2004l/)
        noSecrets(screen)
        interactive = false
    }
    await login({ name: 'default', returning: true })
    const original = saved()
    client = 'oaiapp_second'
    await login({ name: '--new' })
    assert.match((await run(['status'])).stdout, /ChatGPT \(account-1\)/)
    assert.equal(JSON.parse(readFileSync(dir + '/accounts/account-1.json')).client_id, client)
    assert.deepEqual(saved(), original)
    client = 'oaiapp_test'
    await login({ name: 'default', returning: true })
    const reconnected = saved()
    client = 'oaiapp_work'
    await login({ name: 'work', error: 'scope' })
    assert.match((await run(['status'])).stdout, /ChatGPT \(default\)/)
    await login({ name: 'work', returning: true })
    assert.match((await run(['status'])).stdout, /ChatGPT \(work\)/)
    assert.deepEqual(saved(), reconnected)
    await run(['logout', '--forget'])
    assert(!existsSync(dir + '/accounts/work.json'))
    client = 'oaiapp_test'
    await login({ name: 'default', returning: true })
    expire()
    fault = 'invalid_grant'
    await assert.rejects(run(ask), error => {
        noSecrets(error.stderr)
        return error.stderr.includes('tny login')
    })
    assert(!saved().refresh_token)
    await login({ name: 'default', returning: true })
    fault = 'unavailable'
    await assert.rejects(run(['logout'], { SSL_CERT_FILE: home + '/absent' }), error => {
        noSecrets(error.stderr)
        return error.stderr.includes('signed out locally. Revocation unconfirmed')
    })
    const offline = saved()
    for (const field of ['refresh_token', 'access_token', 'id_token'])
        assert(!(field in offline))
    assert.match((await run(['status'], { SSL_CERT_FILE: home + '/absent' })).stdout, /Continue with ChatGPT/)
    console.log('ChatGPT login, identity, refresh, account isolation, logout and terminal checks passed')
}

try {
    if (process.env.TNY_ROUTES_TLA) await cacheRoutes(process.env.TNY_ROUTES_TLA)
    else await checkSignin()
} finally {
    server.close()
    server.closeAllConnections()
    rmSync(home, { recursive: true, force: true })
}
