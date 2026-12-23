import {expect, mock, test} from 'claude-code/testing'

const base = {plugin:'tny-inline', surface:'terminal', viewport:{columns:80,rows:32,isFullscreen:true}} as const
const source = '---\ntny: 1\n---\n<button action="submit">OK</button>\n'
const block = {...base, component:'CodeBlock', requestId:'content-hash', props: {source, language:'tny-md', isClosed:true}} as const
const answer = '~~~tny-md\n' + source + '~~~'
const result = {answer, turnId:'main', durationMs:1, isAborted:false, reason:'answer'} as const

test('unclosed, unmarked, replayed and model-invented blocks remain inert', async $ => {
  for (const props of [block.props, {...block.props, language:'ts'}, {...block.props, isClosed:false},
    {...block.props, source:'tny-live-made-up'}]) {
    const row = await $.ui.mount({...block,props})
    expect(await row.keepsBeneath()).toBe(true)
    expect(await row.find({type:'Client'})).toBeUndefined()
    await row.unmount()
  }
})

test('a missing live turn or an interrupted reply cannot start a helper', async ($, on) => {
  let calls = 0
  on('turn.start', (_, e) => ({turnId:e.turnId}))
  on('turn.complete', (_, e) => ({text:e.answer}))
  on('session.id', () => { calls++; return {value:'session'} })
  await $.turn.complete(result)
  await $.turn.start({text:'sample',turnId:'main'})
  await $.turn.complete({...result, reason:'aborted', isAborted:true})
  await $.turn.complete(result)
  expect(calls).toBe(0)
})

test('an earlier row, invalid syntax or an ordinary reply cannot claim a new action', async ($, on) => {
  mock.env(on, {})
  let seen = 0
  const row = {role:'assistant', text:'some other text', uuid:'new', toolUses:[]}
  on('turn.start', (_, e) => ({turnId:e.turnId}))
  on('turn.complete', (_, e) => ({text:e.answer}))
  on('session.id', () => ({value:'session'}))
  on('session.messages', () => ({value:[row]}))
  on('process.run', (_, e) => {
    seen++
    expect(e.argv).toEqual(['tny-ui','fences','-'])
    return {value:{exitCode:0,stdout:'[{"valid":false}]',stderr:''}}
  })
  await $.turn.start({text:'sample',turnId:'main'})
  await $.turn.complete(result)
  expect(seen).toBe(0)
  row.text = answer
  await $.turn.start({text:'sample',turnId:'second'})
  await $.turn.complete({...result, turnId:'second'})
  expect(seen).toBe(1)
  const ui = await $.ui.mount(block)
  expect(await ui.keepsBeneath()).toBe(true)
  await ui.unmount()
})

test('two identical valid blocks get distinct render identities and old messages stay unchanged', async ($, on) => {
  const text = answer + '\n\n' + answer
  const row = {role:'assistant', text, uuid:'new', toolUses:[]}
  let opens = 0
  let painted = ''
  mock.env(on, {})
  on('turn.start', (_,e) => ({turnId:e.turnId}))
  on('turn.complete', (_,e) => ({text:e.answer}))
  on('session.id', () => ({value:'s'}))
  on('session.messages', () => ({value:[row]}))
  on('process.run', () => ({value:{
    exitCode:0,stderr:'',stdout: JSON.stringify([
      {source,valid:true,start:0,end:answer.length + 1},
      {source,valid:true,start:answer.length+2,end:text.length},
    ])
  }}))
  on('process.open', () => { opens++; return {deny:'Unavailable in this fixture'} })
  on('ui.render', {component:'AssistantMessage'}, (_, e, next) => {
    painted = e.props.text
    return next(e)
  })
  await $.turn.start({turnId:'main',text:'review'})
  await $.turn.complete({...result,answer:text})
  expect(opens).toBe(1)
  const message = {...base,component:'AssistantMessage',props:{text,isFirstOfReply:true}} as const
  const older = await $.ui.mount({...message,requestId:'old'})
  expect(painted).toBe(text)
  await older.unmount()
  const fresh = await $.ui.mount({...message, requestId:'new'})
  const markers = painted.split('\n').filter(line => line.startsWith('tny-live-'))
  expect(markers).toHaveLength(2)
  expect(markers[0]).not.toBe(markers[1])
  await fresh.unmount()
  const failed = await $.ui.mount({...block, props:{...block.props,source:markers[0]}})
  expect(await failed.find({type:'Client'})).toBeUndefined()
  await failed.unmount()
  await $.turn.start({turnId:'next',text:'new question'})
  const detached = await $.ui.mount({...block, props:{...block.props,source:markers[1]}})
  expect(await detached.keepsBeneath()).toBe(true)
  await detached.unmount()
})
