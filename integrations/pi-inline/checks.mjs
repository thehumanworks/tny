import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {performance} from 'node:perf_hooks';
import {resolve} from 'node:path';
import {pathToFileURL} from 'node:url';
const {default:ext} = await import(pathToFileURL(resolve(process.argv[2] || 'tny-inline.ts')).href);
let transform;
const events={};
ext({on(k,f){events[k]=f},registerMarkdownTransformer(f,o){assert.deepEqual(o.messageTypes,['assistant']);transform=f}});
const ctx={messageType:'assistant',isStreaming:false,availableWidth:48};
const md=readFileSync('dashboard.txt','utf8');
const show=(s,x={})=>transform(s,{...ctx,...x});
const result=show(md);
assert.match(result,/╭─+╮/);
assert.match(result,/75%/);
assert.ok(!result.includes('<box') && !result.includes('tny-md'));
assert.ok(result.indexOf("Zürich 界")<result.indexOf("75%") && result.indexOf("75%")<result.indexOf("One suite"));
assert.notEqual(result,show(md,{availableWidth:26}));
assert.equal(result,show(md));
const series=readFileSync('../../crates/ui/examples/documents/series.tny.md','utf8');
const chart='~~~tny-md\n'+series+'\n~~~\n';
for (const availableWidth of [24,80]) {
  const rendered=show(chart,{availableWidth});
  assert.match(rendered,/▁▁█▁/);
  assert.match(rendered,/Max 900 ms r3/);
  assert.match(rendered,/API  -3/);
}
assert.equal(show(md,{messageType:'user'}),md);
assert.equal(show(md,{isStreaming:true}),md);
assert.equal(show(md,{availableWidth:8}),md);
assert.equal(show(md.repeat(2)).split('75%').length,3);
for(const other of [
  md.split('</box>')[0],
  md.replace('75','999'),
  md.replace('75','\x1b'),
  md.replace('tny-md','md'),
  md.replace('3 of 4 suites passed','\x1b]52;c;abc\x07'),
  md.replace(/<box[^]*<\/box>/,'<button action="submit">Send</button>'),
  '~~~~markdown\n'+md+'\n~~~~\n',
  md.repeat(600)
]) assert.equal(show(other),other);
assert.equal(events.before_agent_start({systemPrompt:'system'},{mode:'rpc'}),undefined);
assert.match(events.before_agent_start({systemPrompt:'system'},{mode:'tui'}).systemPrompt,/tny-md/);
const start=performance.now();
for(let i=0;i<1000;i++)show(md.replace('75',String(i%100)));
const elapsed=performance.now()-start;
console.log('PASS standalone, resize, multiple blocks, Unicode, partial text, inert forms, malformed text, controls, nested examples and mode boundaries.');
console.log('1000 transformations in',Math.round(elapsed),'ms');
