// Development only. The extension ships the generated files and the checker
// always uses the installed CLI's Rust compiler.
import {execFileSync} from 'node:child_process'
import {readFileSync, writeFileSync} from 'node:fs'
import {fileURLToPath} from 'node:url'

export const here = path => new URL(path, import.meta.url)
export const documents = file => here('../../crates/ui/examples/documents/' + file)
export const registry = binary => JSON.parse(execFileSync(binary, ['components'], {encoding: 'utf8'}))

function fence(marker) {
  const info = marker === '`' ? '[^`\\n]*' : '[^\\n]*'
  return {
    name: 'markup.fenced_code.block.markdown',
    begin: '^[ \\t]*(' + marker + '{3,})' + info + '$',
    end: '^[ \\t]*\\1' + marker + '*[ \\t]*$'
  }
}

function grammar(components) {
  const tags = Object.keys(components).sort()
  const attributes = [...new Set(tags.flatMap(tag => components[tag].attributes))].sort()
  return {
    name: 'tny Markdown',
    scopeName: 'text.tny.markdown',
    patterns: [
      {
        name: 'meta.frontmatter.tny', begin: '\\A---$', end: '^---$',
        patterns: [
          {name: 'support.type.tny', match: '^tny(?=:)'},
          {name: 'constant.numeric.tny', match: '\\b\\d+\\b'}
        ]
      },
      fence('`'), fence('~'),
      {
        name: 'markup.inline.raw.string.markdown',
        begin: '(?<![\\\\`])(`+)(?!`)', end: '(?<!`)\\1(?!`)'
      },
      {
        name: 'meta.tag.tny',
        begin: '(?<!\\\\)(</?)(' + tags.join('|') + ')(?=\\s|/?>|$)',
        beginCaptures: {
          1: {name: 'punctuation.definition.tag.begin.tny'},
          2: {name: 'entity.name.tag.tny'}
        },
        end: '(/?>)',
        endCaptures: {1: {name: 'punctuation.definition.tag.end.tny'}},
        patterns: [
          {name: 'string.quoted.double.tny', begin: '"', end: '"|$'},
          {name: 'entity.other.attribute-name.tny', match: '(?<=\\s|^)(' + attributes.join('|') + ')(?=[\\s=/>]|$)'},
          {name: 'keyword.operator.assignment.tny', match: '='}
        ]
      },
      {name: 'markup.heading.markdown', match: '^ {0,3}#{1,6}(?=\\s|$)'},
      {name: 'punctuation.definition.list.begin.markdown', match: '^\\s*(?:[-+*]|\\d+[.)])(?=\\s)'},
      {name: 'markup.bold.markdown', match: '\\*\\*[^*<`]+\\*\\*'}
    ]
  }
}

function snippets(components) {
  const files = [...new Set(Object.values(components).map(c => c.example))].sort()
  return Object.fromEntries(files.map(file => {
    const name = file.split('.')[0]
    const body = readFileSync(documents(file), 'utf8').trimEnd().split('\n')
    const tags = Object.keys(components).filter(tag => body.some(line => line.includes('<' + tag))).sort()
    return ['tny ' + name, {
      prefix: 'tny-' + name,
      description: 'Insert ' + file + ' with ' + tags.join(', '),
      body
    }]
  }))
}

export function generate(components) {
  return {
    'tny.tmLanguage.json': grammar(components),
    'examples.code-snippets': snippets(components)
  }
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const components = registry(process.argv[2] ?? 'tny-ui')
  for (const [file, data] of Object.entries(generate(components))) {
    writeFileSync(here(file), JSON.stringify(data, null, 2) + '\n')
  }
}
