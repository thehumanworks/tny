// Exercise the installed interfaces over a real loopback socket with a fake key.
import assert from 'node:assert/strict'
import { createServer } from 'node:http'
import { execFile, spawn } from 'node:child_process'
import { mkdtempSync, mkdirSync, existsSync, readFileSync, writeFileSync, rmSync } from 'node:fs'
import { once } from 'node:events'
import { setTimeout as delay } from 'node:timers/promises'
import { promisify } from 'node:util'
import { resolve } from 'node:path'
import { tmpdir } from 'node:os'

const binary = resolve(process.argv[2], 'tny')
const home = mkdtempSync(tmpdir() + '/tny-test-')
const cwd = home + '/project'
mkdirSync(cwd)
mkdirSync(cwd + '/.git')
const run = promisify(execFile)
const json = JSON.stringify
let commands, requests, incomplete, counts = [], cached = []
const details = [
    { type: 'reasoning.summary', summary: 'fixture', index: 0 },
    { type: 'reasoning.encrypted', data: 'opaque', index: 1 },
]
const server = createServer(async (req, res) => {
    let data = ''
    req.setEncoding('utf8')
    for await (const chunk of req) data += chunk
    const body = JSON.parse(data)
    const step = requests.length
    const tokens = counts[step] ?? 17
    const cache = cached[step] === undefined ? undefined : { cached_tokens: cached[step] }
    requests.push(body)
    const chat = !!body.messages
    const router = req.url.startsWith('/api/')
    assert.equal(body.stream, true)
    assert.equal(req.url, (router ? '/api' : '') + (chat ? '/v1/chat/completions' : '/v1/responses'))
    assert.equal(req.headers.authorization, router ? 'Bearer router-fixture' : 'Bearer fixture')
    assert.equal(req.headers['session-id'], undefined)
    assert.equal(req.headers['thread-id'], undefined)
    const names = (body.tools ?? []).map(t => (t.function ?? t).name)
    assert.deepEqual(names, ['terminal'])
    const cmd = commands[step]
    const batch = cmd ? [cmd].flat() : []
    const calls = batch.map((command, i) => ({
        type: 'function_call', call_id: 'call_' + step + '_' + i,
        name: command.name ?? 'terminal',
        arguments: JSON.stringify(command.args ?? { command }, null, 2),
    }))
    const events = []
    if (chat) {
        assert.equal(body.stream_options.include_usage, true)
        if (router && cmd) for (const detail of details) {
            events.push({ choices: [{ delta: { reasoning_details: [detail] }, finish_reason: null }] })
        }
        const delta = cmd ? { tool_calls: calls.map((c, index) => ({
            index, id: c.call_id, type: 'function',
            function: { name: c.name, arguments: c.arguments },
        })) } : { content: 'done' }
        events.push({ choices: [{ delta, finish_reason: cmd ? 'tool_calls' : 'stop' }] })
        if (tokens) events.push({ choices: [], usage: {
            prompt_tokens: tokens, completion_tokens: 3, prompt_tokens_details: cache,
        } })
    } else {
        assert.equal(body.store, false)
        assert.equal(body.previous_response_id, undefined)
        calls.forEach((item, output_index) =>
            events.push({ type: 'response.output_item.done', item, output_index }))
        if (!cmd) events.push({ type: 'response.output_text.delta', delta: 'done' })
        if (!incomplete) events.push({
            type: 'response.completed',
            response: { status: 'completed', usage: tokens ? {
                input_tokens: tokens, output_tokens: 3, input_tokens_details: cache,
            } : undefined },
        })
    }
    res.writeHead(200, { 'Content-Type': 'text/event-stream' })
    if (!step && cached.length) {
        // Metadata arrives before the first actual text or tool call.
        const meta = chat ? { choices: [{ delta: { role: 'assistant' } }], usage: null }
            : { type: 'response.created' }
        res.write('data: ' + json(meta) + '\n\n')
        await delay(30)
    }
    res.end(events.map(e => 'data: ' + json(e) + '\r\n\r\n').join('') + 'data: [DONE]\n\n')
})
server.listen(0, '127.0.0.1')
await once(server, 'listening')
const base = 'http://127.0.0.1:' + server.address().port + '/v1'
const env = {
    PATH: process.env.PATH, HOME: home, OPENAI_API_KEY: 'fixture', OPENAI_BASE_URL: base,
}
const opts = { cwd, env, timeout: 15000 }
function output(index) {
    const req = requests[index]
    const item = (req.input ?? req.messages).findLast(m => m.role === 'tool' || m.type === 'function_call_output')
    return item.output ?? item.content
}
async function ask(script, flags = [], status = 0, inputs = []) {
    commands = script
    counts = inputs
    requests = []
    const args = ['ask', '--json', ...flags, 'original goal']
    const result = await run(binary, args, opts).catch(e => e)
    assert.equal(result.code ?? 0, status, result.stderr)
    assert.doesNotMatch(result.stderr, /tok\/s/)
    const response = JSON.parse(result.stdout)
    assert.equal(response.usage.requests, requests.length)
    if (status === 0) {
        assert.equal(requests.length, script.length + 1)
        assert.equal(response.output, 'done')
        const reported = requests.map((_, i) => inputs[i] ?? 17)
        assert.equal(response.usage.input_tokens, reported.reduce((a, b) => a + b))
        assert.equal(response.usage.output_tokens, reported.filter(Boolean).length * 3)
    }
    return response
}

async function turnStats(wire) {
    const flags = ['--ephemeral', '--wire-api', wire]
    cached = [100, 0]
    const { usage: u } = await ask(['sleep 0.15'], flags, 0, [100, 300])
    assert.equal(u.reported_requests, 2)
    assert.equal(u.total_tokens, 406)
    assert.equal(u.cached_input_tokens, 100)
    assert.equal(u.uncached_input_tokens, 300)
    assert.equal(u.cache_hit_percent, 25)
    assert.equal(u.cache_miss_percent, 75)
    assert.ok(u.ttft_ms >= 25 && u.elapsed_ms - u.ttft_ms >= 100)
    assert.ok(u.model_ms >= 25 && u.elapsed_ms - u.model_ms >= 100)
    assert.ok(Math.abs(u.tokens_per_second - 6000 / u.model_ms) < 0.06)
    const partial = (await ask(['true'], flags, 0, [100, 0])).usage
    assert.equal(partial.reported_requests, 1)
    for (const key of ['total_tokens', 'tokens_per_second', 'cache_hit_percent',
        'cache_miss_percent', 'uncached_input_tokens']) assert.equal(partial[key], null)
    cached = [0]
    const miss = (await ask([], flags)).usage
    assert.equal(miss.cache_hit_percent, 0)
    assert.equal(miss.cache_miss_percent, 100)
    const mixed = (await ask(['true'], flags)).usage
    assert.equal(mixed.total_tokens, 40)
    assert.equal(mixed.cache_hit_percent, null)
    assert.equal(mixed.cache_miss_percent, null)
    cached = [18]
    const invalid = (await ask([], flags)).usage
    assert.equal(invalid.cache_hit_percent, null)
    assert.equal(invalid.uncached_input_tokens, null)

    counts = [17]
    cached = [11]
    commands = []
    requests = []
    const { stdout, stderr } = await run(binary, ['ask', ...flags, 'plain'], opts)
    assert.equal(stdout, 'done\n')
    assert.match(stderr, /^ [\d.]+ tok\/s · first [\d.]+m?s · total [\d.]+m?s · 17 in 3 out · cache 64.7% hit 35.3% miss\n$/)
    cached = []
    const noCache = (await ask([], flags)).usage
    assert.equal(noCache.total_tokens, 20)
    assert.equal(noCache.cache_hit_percent, null)
    assert.equal(noCache.cache_miss_percent, null)
}

async function promptCache() {
    // Exercise the same Responses endpoint as a ChatGPT login, with a fixture key.
    env.TNY_OPENAI_OAUTH_ISSUER = new URL(base).origin
    const harness = home + '/per-step.lua'
    writeFileSync(harness, `return function(e)
      if #e.commands > 0 then return {run=e.commands} end
      if e.kind == "reply" then return {answer=e.text} end
      return {infer=true, context="Current step: " .. e.kind}
    end`)
    writeFileSync(cwd + '/AGENTS.md', 'Workspace policy')
    const first = await ask(['printf receipt'], ['--agent', harness], 0, [2048, 2304])
    const [start, tool] = requests
    assert.equal(start.input[0].role, 'developer')
    assert.match(start.input[0].content, /You are Tiny/)
    assert.match(start.input[0].content, /Workspace policy/)
    assert.match(start.prompt_cache_key, /^tny-[a-f0-9]{32}$/)
    assert.equal(tool.prompt_cache_key, start.prompt_cache_key)
    assert.ok(start.instructions.includes(first.session_id))
    assert.ok(!start.input[0].content.includes(first.session_id))
    assert.doesNotMatch(start.instructions, /Workspace policy/)
    assert.match(start.instructions, /Current step: start/)
    assert.match(tool.instructions, /Current step: results/)
    assert.match(tool.instructions, /tny context ~2048\//)
    assert.deepEqual(tool.input.slice(0, start.input.length), start.input)
    assert.equal(tool.input.at(-2).arguments, JSON.stringify({ command: 'printf receipt' }, null, 2))
    assert.equal(tool.input.at(-1).type, 'function_call_output')
    const resume = ['--resume', first.session_id]
    await ask([], resume)
    const next = requests[0]
    assert.equal(next.prompt_cache_key, start.prompt_cache_key)
    assert.deepEqual(next.tools, tool.tools)
    assert.deepEqual(next.input.slice(0, tool.input.length), tool.input)
    assert.doesNotMatch(json(next.input), /tny context ~|Current step:/)
    assert.match(next.instructions, /tny context ~2304\//)
    const fresh = await ask([], [])
    assert.notEqual(fresh.session_id, first.session_id)
    assert.deepEqual(requests[0].input[0], start.input[0])
    assert.equal(requests[0].prompt_cache_key, start.prompt_cache_key)
    assert.ok(requests[0].instructions.includes(fresh.session_id))
    writeFileSync(cwd + '/AGENTS.md', 'Updated policy')
    await ask([], resume)
    assert.notEqual(requests[0].prompt_cache_key, start.prompt_cache_key)
    assert.match(requests[0].input[0].content, /Updated policy/)
    assert.doesNotMatch(json(requests[0]), /Workspace policy/)
    await ask([], ['--ephemeral', '--model', 'gpt-6.1-sol'])
    assert.equal(requests[0].prompt_cache_key, undefined)
    assert.match(requests[0].instructions, /Updated policy/)
    assert.equal(requests[0].input[0].role, 'user')
    meter(0)
    delete env.TNY_OPENAI_OAUTH_ISSUER
}

async function providers() {
    const flags = ['--provider', 'openrouter']
    // The OpenAI credentials in opts must never be the fallback for another profile.
    await assert.rejects(run(binary, [...flags, 'status'], opts), /set OPENROUTER_API_KEY/)
    env.OPENROUTER_API_KEY = 'router-fixture'
    await run(binary, [...flags, 'status'], opts) // no settings.json or base URL
    env.OPENROUTER_BASE_URL = new URL('/api/v1/', base).href
    await ask([], [...flags, '--ephemeral'])
    assert.equal(requests[0].model, 'openai/gpt-6.3-astra')
    assert.ok(requests[0].input)
    env.OPENROUTER_MODEL = 'openai/gpt-6.2-sol'
    const chat = [...flags, '--wire-api', 'chat']
    const result = await ask(['test -z "$OPENROUTER_API_KEY" && printf routed'], chat)
    assert.equal(result.provider, 'openrouter')
    assert.equal(requests[0].model, env.OPENROUTER_MODEL)
    assert.equal(output(1), 'exit: 0\nrouted')
    const [assistant, tool] = requests[1].messages.slice(-3)
    assert.deepEqual(assistant.reasoning_details, details)
    assert.equal(assistant.tool_calls[0].id, tool.tool_call_id)
    await ask([], [...chat, '--resume', result.session_id])
    assert.deepEqual(requests[0].messages.find(m => m.tool_calls).reasoning_details, details)
    const responses = [...flags, '--resume', result.session_id, '--wire-api', 'responses']
    await ask(['printf responses'], responses)
    assert.doesNotMatch(json(requests[0].input), /reasoning_details|opaque/)
    assert.equal(requests[0].model, env.OPENROUTER_MODEL)
    assert.equal(output(1), 'exit: 0\nresponses')
    const [call, receipt] = requests[1].input.slice(-3)
    assert.equal(call.type, 'function_call')
    assert.equal(receipt.type, 'function_call_output')
    assert.equal(receipt.call_id, call.call_id)
    await ask([], responses)
    assert.ok(requests[0].input.some(item => item.output === receipt.output))

    const settings = home + '/.tny/settings.json'
    writeFileSync(settings, json({ openrouter: { wire_api: 'chat', context_window: 32000 } }))
    await ask([], [...flags, '--ephemeral'])
    assert.ok(requests[0].messages)
    assert.match(meter(0), /\/32000 tokens/)
    env.OPENROUTER_CONTEXT_WINDOW = '64000'
    await ask([], [...flags, '--ephemeral', '--wire-api', 'responses'])
    assert.ok(requests[0].input)
    assert.match(meter(0), /\/64000 tokens/)
    await ask([], [...flags, '--ephemeral', '--context-window', '128000'])
    assert.match(meter(0), /\/128000 tokens/)
    delete env.OPENROUTER_CONTEXT_WINDOW
    rmSync(settings)

    env.MY_GATEWAY_API_KEY = 'fixture'
    env.MY_GATEWAY_BASE_URL = base
    const custom = ['--provider', 'my-gateway', '--model', 'gpt-6.2-sol', '--ephemeral']
    await ask([], custom)
    assert.ok(requests[0].messages)
    assert.equal(requests[0].model, 'gpt-6.2-sol')
    await ask([], [...custom, '--wire-api', 'responses'])
    assert.ok(requests[0].input)
}

function meter(index) {
    const req = requests[index]
    const items = req.input ?? req.messages
    const hints = items.filter(m => m.content?.startsWith('tny context ~'))
    assert.deepEqual(hints, [items.at(-1)])
    assert.equal(hints[0].role, req.messages ? 'system' : 'developer')
    return hints[0].content
}

async function pressure(wire) {
    const flags = ['--wire-api', wire]
    const high = /compact 'HANDOVER'/
    const result = await ask([
        'printf first', 'tny context list', "tny context compact 'resume task'", 'tny context clear',
    ], flags, 0, [218000, 219300, 225000, 225000, 219300])
    assert.match(meter(0), /\/258000 tokens/)
    assert.match(meter(1), /~84% used/)
    assert.doesNotMatch(meter(1), high)
    assert.match(meter(2), /~85% used/)
    assert.match(meter(2), high)
    const list = JSON.parse(output(2).slice(8))
    assert.equal(list.context_window, 258000)
    assert.equal(list.context_percent, 85)
    assert.match(json(requests[2]), /original goal/)
    assert.match(json(requests[3]), /resume task/)
    assert.doesNotMatch(json(requests[3]), /original goal/)
    assert.doesNotMatch(meter(3), high)
    assert.doesNotMatch(meter(4), high)
    const saved = await run(binary, ['session', result.session_id], opts)
    assert.doesNotMatch(saved.stdout, /tny context ~|HANDOVER/)
    assert.equal(JSON.parse(saved.stdout).messages.length, 10)
    await ask(["tny context fork 'short child'"], [...flags, '--resume', result.session_id], 0, [219300, 219300])
    assert.match(meter(0), high)
    assert.match(meter(1), high)
    const child = output(1).split(' ').at(-1)
    await ask([], [...flags, '--resume', child])
    assert.doesNotMatch(meter(0), high)
    await ask([], [...flags, '--resume', result.session_id, '--model', 'other-model'])
    assert.doesNotMatch(meter(0), high)
    await ask(["printf '%06000d' 1"], [...flags, '--ephemeral', '--context-window', '2500'], 0, [0, 0])
    assert.doesNotMatch(meter(0), high)
    assert.match(meter(1), high)
}

async function context(chat, saved) {
    const flags = ['--wire-api', chat ? 'chat' : 'responses']
    if (!saved) flags.push('--ephemeral')
    const result = await ask([
        "echo 'echo reusable' > repeat.sh",
        ['sh repeat.sh', 'printf together'],
        ...Array(10).fill("printf '%03700dMIDDLE%03700d' 0 0"),
        'tny context list 0 reusable',
        "tny context compact 'retained €' 4,0",
        "tny context compact 'invalid' 99999",
        'tny context clear',
        'tny context read 0',
        "tny context fork 'independent' 0,4",
    ], flags)
    assert.equal(!!requests[0].messages, chat)
    assert.equal(!!result.session_id, saved)
    assert.equal(json(requests[12]).match(/MIDDLE/g).length, 20)
    const list = JSON.parse(output(13).slice(8))
    assert.equal(list.last_input_tokens, 17)
    assert.ok(list.messages.some(x => x.index === 4 && x.active))
    const selected = requests[14].messages ?? requests[14].input
    assert.ok(selected.some(x => x.role === 'assistant' && x.content === 'retained €'))
    assert.match(json(selected), /original goal/)
    assert.match(json(selected), /exit: 0\\nreusable/)
    assert.match(json(selected), /exit: 0\\ntogether/)
    assert.doesNotMatch(json(selected), /MIDDLE/)
    assert.match(output(15), /error:/)
    assert.match(json(requests[15]), /original goal/)
    assert.doesNotMatch(json(requests[16]), /original goal|retained|MIDDLE/)
    assert.match(output(17), /original goal/)
    if (!saved) {
        assert.match(output(18), /requires a saved session/)
        return
    }
    const child = output(18).split(' ').at(-1)
    assert.match(child, /^[0-9a-f]{16}$/)
    await ask([], [...flags, '--resume', child])
    assert.match(json(requests[0]), /independent/)
    assert.match(json(requests[0]), /reusable/)
    assert.doesNotMatch(json(requests[0]), /cleared|MIDDLE/)
    await ask([], [...flags, '--resume', result.session_id])
    assert.match(json(requests[0]), /context cleared/)
    assert.doesNotMatch(json(requests[0]), /MIDDLE/)
    const file = await run(binary, ['session', result.session_id], opts)
    const savedSession = JSON.parse(file.stdout)
    assert.equal(savedSession.messages[0].content, 'original goal')
    assert.equal(savedSession.messages.filter(x => x.content?.includes('MIDDLE')).length, 10)
}

// An interrupted runner cannot leave a second writer or cause command replay.
async function isolation() {
    commands = ['echo ready > started; sleep 30; echo late > unexpected']
    requests = []
    const child = spawn(binary, ['ask', '--json', 'lock test'], opts)
    const exited = once(child, 'exit')
    for (let i = 0; i < 300 && !existsSync(cwd + '/started'); ++i)
        await new Promise(resolve => setTimeout(resolve, 10))
    assert.ok(existsSync(cwd + '/started'))
    const ids = await run(binary, ['sessions', '--json'], opts)
    const id = JSON.parse(ids.stdout)[0]
    await assert.rejects(run(binary, ['ask', '--resume', id, 'overlap'], opts), /busy/)
    child.kill('SIGINT')
    assert.equal((await exited)[0], 130)
    await ask([], ['--resume', id])
    assert.match(outputOfTool(requests[0]), /interrupted/)
    assert.ok(!existsSync(cwd + '/unexpected'))
}

function outputOfTool(request) {
    return request.input.find(item => item.type === 'function_call_output').output
}

// Local medians, alternating binaries against the exact same provider.
async function measure(other) {
    const before = resolve(other)
    const after = binary
    console.log('commands,bytes_per_result,saved,runs,before_ms,after_ms')
    for (const [steps, bytes, save, runs] of [
        [-1, 0, false, 35], [0, 0, false, 21], [1, 1, true, 17],
        [10, 1, false, 13], [20, 1, true, 11], [40, 7000, true, 9],
    ]) {
        commands = Array(Math.max(0, steps)).fill(bytes === 1 ? 'printf x' : 'printf %07000d 0')
        const times = new Map([[before, []], [after, []]])
        const args = steps < 0 ? ['--version'] :
            ['ask', '--json', ...(save ? [] : ['--ephemeral']), 'hello']
        for (let i = 0; i < runs; i++) {
            for (const file of (i % 2 ? [before, after] : [after, before])) {
                requests = []
                const dir = mkdtempSync(home + '/run-')
                const runEnv = { ...env, HOME: dir }
                const t = performance.now()
                const result = await run(file, args, { cwd: dir, env: runEnv, timeout: 15000 })
                times.get(file).push(performance.now() - t)
                assert.equal(requests.length, steps + 1)
                if (steps > 0) assert.equal(output(steps), 'exit: 0\n' + (bytes === 1 ? 'x' : '0'.repeat(bytes)))
                if (steps >= 0) assert.equal(JSON.parse(result.stdout).output, 'done')
            }
        }
        const median = file => times.get(file).sort((a, b) => a - b)[runs >> 1].toFixed(2)
        console.log([steps, bytes, +save, runs, median(before), median(after)].join(','))
    }
}

async function test() {
    const { version } = JSON.parse(readFileSync('release.json'))
    assert.equal((await run(binary, ['--version'], opts)).stdout, `tny ${version}\n`)
    const defaultModel = 'gpt-6.3-astra'
    const { stdout: help } = await run(binary, ['--help'], opts)
    assert.ok(help.includes(defaultModel))
    const { stdout: every } = await run(binary, ['goals', '--model', 'show', 'every', '--help'], opts)
    assert.match(every, /Usage: tny goals every \[OPTIONS\] <SECONDS> <TEXT>/)
    assert.ok(every.includes('--model') && every.includes('--json'))
    assert.ok(!every.includes('--device'))
    await ask([], ['--ephemeral'])
    assert.equal(requests[0].model, defaultModel)
    await ask([], ['--ephemeral', '--model', 'gpt-6.2-sol'])
    assert.equal(requests[0].model, 'gpt-6.2-sol')
    for (const wire of ['chat', 'responses']) await turnStats(wire)
    env.OPENAI_MODEL = 'gpt-6.2-sol'
    await ask([
        { name: 'run_code', args: { code: "open('hidden','w')" } },
        { name: 'write_file', args: { path: 'hidden', content: 'wrong' } },
        'printf "%09000dEND" 0', 'tny memory set key forbidden',
        'test -z "$OPENAI_API_KEY" && echo future-instruction > AGENTS.md',
        'echo error >&2; exit 7',
    ], ['--ephemeral'])
    for (const i of [1, 2]) assert.match(output(i), /only terminal is exposed/)
    assert.match(output(3), /tny context read @/)
    assert.match(output(4), /ephemeral/)
    assert.equal(output(6), 'exit: 7\nerror\n')
    assert.ok(!existsSync(cwd + '/hidden') && !existsSync(home + '/.tny'))
    await context(false, false)
    await context(true, false)
    assert.ok(!existsSync(home + '/.tny'))
    await ask(["tny memory set key 'use repeat.sh'", 'tny memory get key'])
    assert.match(json(requests[0]), /future-instruction/)
    assert.equal(output(2), 'exit: 0\nuse repeat.sh')
    await context(false, true)
    await context(true, true)
    // Without a reported count, the meter estimates a third of all that is sent.
    commands = []
    requests = []
    await run(binary, ['ask', '--json', 'x'.repeat(9000)], opts)
    const sent = requests[0].instructions.length + 9000
    const estimate = 3 * Number(meter(0).match(/~(\d+)\//)[1])
    assert.ok(estimate >= sent && estimate < sent + 1500, `${estimate} for ${sent}`)
    const mine = `return function(e)
      if #e.commands > 0 then return {run=e.commands} end
      if e.kind == "reply" then return {answer=e.text} end
      return {infer=true}
    end -- mine`
    const apply = `tny agent apply <<'LUA'\n${mine}\nLUA`
    await ask([
        "tny agent define probe 'Probe words'", 'tny agent list', 'tny agent show probe',
        apply, 'tny agent show', 'tny agent rollback', 'tny agent show',
        apply, 'tny agent reset', 'tny agent show',
    ])
    assert.match(output(2), /probe/)
    assert.match(output(3), /Probe words/)
    assert.match(output(5), /-- mine/)
    for (const i of [7, 10]) assert.doesNotMatch(output(i), /-- mine|error:/)
    for (const wire of ['chat', 'responses']) await pressure(wire)
    await assert.rejects(run(binary, ['--context-window', '0', 'status'], opts), /positive/)

    await ask([['tny context clear', 'printf other'], 'tny context compact "small"'])
    assert.match(json(requests[1]), /single terminal call/)
    assert.doesNotMatch(json(requests[2]), /original goal/)
    await ask(['touch forbidden'], ['--permission-mode', 'ask'])
    assert.match(output(1), /permission denied/)
    incomplete = true
    await ask(['touch forbidden'], [], 1)
    incomplete = false
    assert.ok(!existsSync(cwd + '/forbidden'))
    const stopped = await ask(['printf x'], ['--max-steps', '1'], 1)
    assert.match(stopped.error, /step limit/)
    assert.equal(stopped.usage.total_tokens, 20)
    assert.ok(stopped.usage.ttft_ms !== null && stopped.usage.elapsed_ms >= stopped.usage.ttft_ms)
    assert.equal(requests.length, 1)
    await isolation()
    await providers()
    delete env.OPENAI_MODEL
    await promptCache()
    console.log('CLI, terminal, context, resume, OpenRouter and compatible providers OK')
}
try {
    if (process.argv[3]) await measure(process.argv[3])
    else await test()
} finally {
    server.close()
    rmSync(home, { recursive: true, force: true })
}
