// Only these fixed argv are invoked. All document and event data travel over
// stdin. The mod runtime owns the child, including termination on unload.
const utf8 = new TextEncoder()
const limit = 1 << 20

export class InvalidEdit extends Error {}

export async function locate($, text) {
  const path = await $.env.get('TNY_UI_BIN')
  if (path && !path.startsWith('/')) throw new Error('Expected an absolute executable path')
  const binary = path || 'tny-ui'
  const bytes = utf8.encode(text)
  if (bytes.length > limit) return
  const out = await $.process.run([binary, 'fences', '-'], {stdin: text, timeoutMs: 3000})
  if (out.exitCode !== 0 || out.isStdoutTruncated) return
  const records = []
  const decoder = new TextDecoder()
  let marked = '', cursor = 0
  for (const {valid, source, start, end} of JSON.parse(out.stdout)) {
    if (!valid) continue
    // Closed CodeBlock IDs are content-based in 2.1.355. Give each occurrence
    // a distinct render-only identity. The stored message is never rewritten.
    const key = crypto.randomUUID()
    const marker = 'tny-live-' + key
    marked += decoder.decode(bytes.slice(cursor, start))
    marked += '~~~tny-md\n' + marker + '\n~~~' + (bytes[end - 1] === 10 ? '\n' : '')
    records.push({key, marker, binary, source, edits: new Map(), actions: 0, page: 0})
    cursor = end
  }
  if (!records.length) return
  return {records, marked: marked + decoder.decode(bytes.slice(cursor))}
}

export async function close($, record) {
  const token = record?.token
  if (!token) return
  record.token = undefined
  try { await $.process.close({token}) } catch { /* Already gone. */ }
}

async function request($, record, body) {
  const {token} = record
  if (!token) throw new Error('Detached')
  const id = ++record.id
  const text = JSON.stringify({...body, v: 1, id}) + '\n'
  if (utf8.encode(text).length > limit) throw new Error('Request too large')
  await $.process.send({token, text})
  let line = '', bytes = 0
  while (!line.includes('\n')) {
    const part = await $.process.read({token})
    if (part.stream !== 'stdout' || !part.text) throw new Error('Helper lost')
    bytes += utf8.encode(part.text).length
    if (bytes > limit + 1) throw new Error('Reply too large')
    line += part.text
  }
  const reply = JSON.parse(line)
  if (line.indexOf('\n') !== line.length - 1 || reply.v !== 1 || reply.id !== id || token !== record.token) {
    throw new Error('Stale response')
  }
  if (!reply.ok) {
    if (reply.error?.code === 'event') throw new InvalidEdit(reply.error.message)
    throw new Error('Helper lost')
  }
  return reply.result
}

async function exchange($, record, op) {
  const controller = new AbortController()
  try {
    return await Promise.race([
      request($, record, op),
      $.clock.sleep(3000, {signal: controller.signal}).then(() => { throw new Error('Timeout') })
    ])
  } finally {
    controller.abort()
  }
}

export async function update($, record, op) {
  const result = await exchange($, record, {
    ...op, session: record.session, instance: record.key, revision: 1
  })
  if (result.instance !== record.key || result.revision !== 1) throw new Error('Stale response')
  record.frame = result
  record.event = crypto.randomUUID()
  return result
}

export async function open($, record) {
  const {token} = await $.process.open({argv: [record.binary, 'bridge', '--stdio']})
  record.token = token
  record.id = 0
  const hello = await exchange($, record, {op: 'hello'})
  if (!hello.session || hello.maxLine !== limit) throw new Error('Unsupported helper')
  record.session = hello.session
  record.width = 72
  const viewport = {width: record.width, height: 23, images: 'text'}
  const result = await update($, record, {op: 'open', source: record.source, viewport})
  if (result.document?.version !== 1 || result.outcome !== null) throw new Error('Invalid document')
  record.controls = []
  function visit(node) {
    if (['input', 'check', 'slider', 'choice', 'button'].includes(node.kind) ||
        (node.kind === 'series' && node.attrs.id && node.attrs.ids)) {
      record.controls.push({...node, id: node.attrs.id ?? node.attrs.action})
    }
    node.children.forEach(visit)
  }
  result.document.nodes.forEach(visit)
}
