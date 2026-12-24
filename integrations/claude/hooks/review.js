import {close, InvalidEdit, locate, open, update} from './bridge.js'

const failure = 'Review unavailable · Request a fresh form'
const keys = ['prev', 'next', 'up', 'down', 'left', 'right', 'page_up', 'page_down', 'activate', 'toggle']
let live
let waiting
let generation = 0

async function detach($) {
  generation++
  waiting = undefined
  const previous = live
  live = undefined
  await close($, previous?.active)
}

async function current($, record) {
  const owner = live
  if (!owner || owner.active !== record || record.done) return false
  const session = await $.session.id()
  const last = (await $.session.messages({last: 1})).at(-1)
  return live === owner && session === owner.session && last?.uuid === owner.uuid &&
    last.role === 'assistant' && last.text === owner.text && owner.active === record && !record.done
}

async function start($, record) {
  if (!live || live.active || record.done || !live.records.includes(record)) return
  live.active = record
  record.busy = true
  try {
    if (!await current($, record)) throw new Error('Stale')
    await open($, record)
    if (!record.frame.interactive) record.done = 'Preview'
  } catch {
    record.done = failure
  } finally {
    record.busy = false
    if (record.done || live?.active !== record) {
      if (live?.active === record) live.active = undefined
      await close($, record)
    }
  }
}

async function complete($, event) {
  await detach($)
  if (event.reason !== 'answer' || !event.answer.includes('tny-md')) return
  const epoch = generation
  const session = await $.session.id()
  const row = (await $.session.messages({last: 1})).at(-1)
  if (!row?.uuid || row.role !== 'assistant' || row.text !== event.answer) return
  const found = await locate($, row.text)
  if (!found || epoch !== generation) return
  live = {...found, text: row.text, uuid: row.uuid, session}
  await start($, found.records[0])
  if (epoch === generation) {
    live.ready = true
    await $.ui.invalidate('ui.render')
  }
}

async function input($, r, event) {
  return update($, r, {op: 'input', event})
}

async function commit($, r, reply) {
  // Consume in the helper, then retire the local capability before touching
  // the composer. A failed append must never cause a second delivery.
  const owner = live
  if (!await current($, r)) throw new Error('Stale')
  r.done = reply.outcome.status === 'cancelled' ? 'Cancelled' : failure
  r.edits.clear()
  r.frame = undefined
  await close($, r)
  if (owner === live && reply.outcome.status === 'submitted' && typeof reply.draft === 'string') {
    const box = await $.prompt.read()
    if (owner === live && owner.active === r) {
      const result = await $.prompt.fill({mode: 'append', text: (box.text ? ' · ' : '') + 'Reviewed · ' + reply.draft})
      if (result.isFilled) r.done = 'Added to draft'
    }
  }
  if (owner === live) owner.active = undefined
}

function hit(frame, x, y) {
  return frame.frame.hits.find(h => h.y === y && x >= h.x && x < h.x + h.width)
}

async function act($, r, event, action) {
  if (!live || live.active !== r || !r.requestId || r.busy || r.done || r.event !== event) return
  r.event = crypto.randomUUID()
  r.actions++
  r.busy = true
  r.note = ''
  try {
    if (!await current($, r)) throw new Error('Stale')
    const previous = r.frame
    // Cancel and reset discard pending native edits, even invalid ones.
    if (action.type === 'pointer' || action.type === 'activate') {
      const id = action.type === 'pointer' ? hit(previous, action.x, action.y)?.id : previous.focus
      const command = r.controls.find(c => c.id === id)?.attrs.action
      if (command === 'cancel' || command === 'reset') action = {type: command}
    }
    if (action.type === 'cancel' || action.type === 'reset') {
      r.edits.clear()
    } else {
      for (const [id, value] of r.edits) {
        await input($, r, {type: 'set', id, value})
        if (r.edits.get(id) === value) r.edits.delete(id)
      }
      if (r.edits.size) throw new InvalidEdit('Review the latest edit and try again.')
    }
    if (action.type === 'pointer') {
      const first = hit(previous, action.x, action.y)
      const now = hit(r.frame, action.x, action.y)
      if (!first || first.id !== now?.id || first.option !== now?.option) {
        throw new InvalidEdit('Select the control again after layout changes.')
      }
      if (now.kind === 'input') r.note = 'Use the native text field above the prompt · Ctrl+X Tab'
    }
    if (action.type === 'submitButton') {
      // A native button can be outside the visible viewport. Focus the exact
      // control, including when there are multiple submit buttons.
      for (let n = 0; n < r.controls.length && r.frame.focus !== action.id; n++) {
        await input($, r, {type: 'next'})
      }
      if (r.frame.focus !== action.id) throw new Error('Inactive')
      action = {type: 'activate'}
    }
    if (!await current($, r)) throw new Error('Stale')
    const reply = await input($, r, action)
    if (reply.outcome) await commit($, r, reply)
  } catch (error) {
    if (error instanceof InvalidEdit) {
      // Even a rejected edit can move a required-field notice and invalidate
      // pointer geometry. Refresh it before taking another press.
      r.note = error.message
      try {
        await update($, r, {op: 'render', viewport: {width: r.width, height: 23, images: 'text'}})
        return
      } catch { /* stream lost */ }
    }
    r.done = failure
    if (live?.active === r) live.active = undefined
    await close($, r)
  } finally {
    r.busy = false
    await $.ui.invalidate('ui.render')
  }
}

function native($, e, r) {
  const {Box, Text, Input, Button, Select} = $.ui.resolve(e)
  const controls = r.controls
  const revision = r.actions
  const send = action => revision === r.actions && act($, r, r.event, action)
  const lines = []
  const group = (...children) => Box({flexDirection: 'row', columnGap: 1, children})
  const page = Math.min(5, Math.max(1, (e.props.maxRows || 8) - 3))
  const offset = Math.floor(Math.min(r.page, controls.length - 1) / page) * page
  const visible = controls.slice(offset, offset + page)
  for (const [i, node] of visible.entries()) {
    const {id, kind, attrs} = node
    const key = r.key + '-' + id
    const value = r.edits.get(id) ?? r.frame.values[id]
    const props = {key, ...(i === 0 ? {autoFocus: true} : {})}
    const set = value => send({type: 'set', id, value})
    if (kind === 'input') {
      const change = text => {
        if (live?.active === r && !r.done) r.edits.set(id, text)
      }
      const next = visible[i + 1]?.id
      lines.push(Input({...props, label: attrs.label, value, submitLabel: 'apply', onInput: change,
        onSubmit: async text => {
          change(text)
          await send({type: 'next'})
          if (next && !r.note && live?.active === r) await $.ui.focus({requestId: e.requestId, key: r.key + '-' + next})
        }}))
    } else if (kind === 'check') {
      lines.push(Button({...props, label: (value ? '☑ ' : '☐ ') + node.text, onPress: () => set(!value)}))
    } else if (kind === 'choice' || kind === 'series') {
      const samples = attrs.values?.split(',')
      const options = kind === 'series'
        ? attrs.ids.split(',').map((id, i) => ({value: id.trim(), label: id.trim() + ' · ' + samples[i].trim() + ' ' + attrs.unit}))
        : node.children.map(n => ({value: n.attrs.value, label: n.text}))
      lines.push(Select({...props, label: attrs.label, options, ...(value === null ? {} : {value}), onSelect: set}))
    } else if (kind === 'slider') {
      lines.push(group(
        Text({children: [attrs.label + ' ' + value]}),
        Button({...props, label: '−', onPress: () => set(Math.max(+attrs.min, value - 1))}),
        Button({key: key + '+', label: '+', onPress: () => set(Math.min(+attrs.max, value + 1))})
      ))
    } else {
      const action = attrs.action === 'submit' ? {type: 'submitButton', id} : {type: attrs.action}
      lines.push(Button({...props, label: node.text, onPress: () => send(action)}))
    }
  }
  const footer = []
  if (controls.length > page) footer.push(Button({key: r.key + '-page', label: 'More fields', onPress: async () => {
    if (live?.active !== r || r.done) return
    r.page = offset + page >= controls.length ? 0 : offset + page
    await $.ui.invalidate('ui.render')
  }}))
  if (!visible.some(n => n.attrs.action === 'cancel')) footer.push(Button({
    key: r.key + '-exit', label: 'Cancel review', onPress: () => send({type: 'cancel'})
  }))
  if (footer.length) lines.push(group(...footer))
  lines.push(Text({dimColor: true, children: [r.note || 'Ctrl+X Tab · focus fields   Esc · return   Submit adds to draft']}))
  return Box({flexDirection: 'column', children: lines})
}

async function revoke($, e, next) {
  if (!e.agentId) await detach($)
  return next(e)
}

export function register(on) {
  on('turn.start', async ($, e, next) => {
    if (!e.agentId) {
      await detach($)
      waiting = e.turnId
    }
    return next(e)
  })
  on('session.load', revoke).catch(($, e, next) => next(e))
  on('session.compact', revoke).catch(($, e, next) => next(e))
  on('session.end', revoke)
  on('turn.complete', async ($, e, next) => {
    const result = await next(e)
    if (!e.agentId && waiting && waiting === e.turnId) {
      try { await complete($, e) } catch { await detach($) }
    }
    return result
  })
  on('ui.render', {component: 'AssistantMessage'}, ($, e, next) => {
    if (e.surface !== 'terminal' || e.props.isSummary || !live?.ready ||
        e.requestId !== live.uuid || e.props.text !== live.text) return next(e)
    return next({...e, props: {...e.props, text: live.marked}})
  })
  on('ui.render', {component: 'CodeBlock'}, async ($, e, next) => {
    if (!live || e.props.language !== 'tny-md' || !e.props.isClosed) return next(e)
    const r = live.records.find(r => e.props.source === r.marker || e.props.source === r.marker + '\n')
    if (!r) return next(e)
    const {Client, Text} = $.ui.resolve(e)
    const label = text => Text({children: [text]})
    const width = Math.min(100, Math.max(1, (e.viewport?.columns ?? 80) - 8))
    if (r.done === 'Preview') {
      // A transcript can scroll. Use the full text renderer instead of a
      // viewport, and restore the original source if it cannot be delivered.
      if (r.preview?.width === width) return label(r.preview.text)
      try {
        const rendered = await $.process.run([r.binary, 'render', '--width', String(width), '-'],
          {stdin: r.source, timeoutMs: 3000})
        if (!rendered.exitCode && !rendered.isStdoutTruncated && rendered.stdout.length <= 65536) {
          const text = rendered.stdout.replace(/\n$/, '')
          r.preview = {width, text}
          return label(text)
        }
      } catch { /* use the native code block below */ }
      return next({...e, props: {...e.props, source: r.source}})
    }
    if (r.done) return label(r.done)
    if (live.active !== r || !r.frame) return label('Queued for review')
    r.requestId = e.requestId
    if (width !== r.width && !r.busy) {
      r.busy = true
      try {
        await update($, r, {op: 'render', viewport: {width, height: 23, images: 'text'}})
        r.width = width
      } catch {
        r.done = failure
        if (live?.active === r) live.active = undefined
        await close($, r)
        return label(failure)
      } finally {
        r.busy = false
      }
    }
    return Client({key: r.key, module: './client.js', width, height: r.frame.plain.length + 1,
      props: {rows: r.frame.plain, event: r.event, note: r.note || ''}})
  })
  on('ui.message', async ($, e, next) => {
    const r = live?.active
    if (!r || e.component !== 'CodeBlock' || e.element !== r.key || e.requestId !== r.requestId ||
        e.surface !== 'terminal' || !e.data) return next(e)
    const {event, type, x, y} = e.data
    if (type === 'toggle' && r.controls.some(c => c.id === r.frame.focus && c.kind === 'input')) return {}
    if (keys.includes(type)) await act($, r, event, {type})
    else if (type === 'pointer' && Number.isInteger(x) && Number.isInteger(y) && x >= 0 && y >= 0) {
      await act($, r, event, {type, x, y, phase: 'down'})
    }
    return {}
  })
  on('ui.render', {component: 'AbovePrompt'}, ($, e, next) => {
    if (e.surface !== 'terminal' || !live?.ready || e.props.hasSurvey || e.props.isCollapsed) return next(e)
    const r = live.active
    if (r?.controls && !r.done) return native($, e, r)
    const pending = live.records.find(item => !item.done && item !== r)
    if (r || !pending) return next(e)
    const {Button} = $.ui.resolve(e)
    return Button({key: pending.key, label: 'Next review', autoFocus: true, onPress: async () => {
      await start($, pending)
      await $.ui.invalidate('ui.render')
    }})
  })
}
