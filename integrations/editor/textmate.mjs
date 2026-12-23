// Release check using VS Code's tokenizer, separate from the offline smoke test.
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import {createRequire} from 'node:module'
import onig from 'vscode-oniguruma'
import tm from 'vscode-textmate'
import {here} from './generate.mjs'

const path = here('tny.tmLanguage.json')
const definition = tm.parseRawGrammar(readFileSync(path, 'utf8'), path.pathname)
const require = createRequire(import.meta.url)
await onig.loadWASM(readFileSync(require.resolve('vscode-oniguruma/release/onig.wasm')))
const registry = new tm.Registry({
  onigLib: Promise.resolve({
    createOnigScanner: patterns => new onig.OnigScanner(patterns),
    createOnigString: string => new onig.OnigString(string)
  }),
  loadGrammar: async scope => scope === definition.scopeName ? definition : null
})
const grammar = await registry.loadGrammar(definition.scopeName)
function tokens(lines, scope = 'entity.name.tag.tny') {
  let stack = tm.INITIAL
  const words = []
  for (const line of lines) {
    const result = grammar.tokenizeLine(line, stack)
    stack = result.ruleStack
    for (const token of result.tokens) {
      if (token.scopes.includes(scope)) words.push(line.slice(token.startIndex, token.endIndex))
    }
  }
  return words
}
const examples = JSON.parse(readFileSync(here('examples.code-snippets')))
for (const {body} of Object.values(examples)) {
  const tags = [...body.join('\n').matchAll(/<\/?(\w+)/g)].map(m => m[1])
  assert.deepEqual(tokens(body), tags)
  assert.deepEqual(tokens(body, 'support.type.tny'), ['tny'])
}
const valid = '<button action="submit">Go</button>'
for (const [open, close] of [['````ts', '`````'], ['~~~', '~~~~']]) {
  assert.deepEqual(tokens([open, '```', valid, close, valid]), ['button', 'button'])
}
assert.deepEqual(tokens(['\t    ~~~html', '    ' + valid, '\t    ~~~~', valid]), ['button', 'button'])
assert.deepEqual(tokens(['``a`' + valid + '``', valid]), ['button', 'button'])
assert.deepEqual(tokens(['`one', valid, 'two`', valid]), ['button', 'button'])
assert.deepEqual(tokens(['<input id="a" label="test"', '  required />'], 'entity.other.attribute-name.tny'), ['id', 'label', 'required'])
assert.deepEqual(tokens(['<unknown>', '<inputevent>', '\\<divider />']), [])
registry.dispose()
console.log('TextMate tokenized all four documents, inert code and multiline attributes')
