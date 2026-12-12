const { readFileSync } = require('node:fs')
const { Script } = require('node:vm')
const { test } = require('node:test')
const assert = require('node:assert/strict')

test('generated JavaScript examples use the published package and parse', () => {
  const declarations = readFileSync(require('node:path').join(__dirname, '../index.d.ts'), 'utf8')
  const examples = [...declarations.matchAll(/\* ```javascript\n([\s\S]*?)\n\s*\* ```/g)]
  assert.ok(examples.length > 0)
  for (const [, example] of examples) {
    const source = example.split('\n').map((line) => line.replace(/^\s*\* ?/, '')).join('\n')
    assert.doesNotMatch(source, /@fast-yaml\/core/)
    new Script(`async function example() {\n${source}\n}`)
  }
})
