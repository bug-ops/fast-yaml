// Checks the packed npm tarball the way a consumer sees it: README examples type-check and run,
// and the declarations compile under both module resolutions with `skipLibCheck` off.
// Needs a built addon in nodejs/ and Node.js with type stripping (24+). Run: node scripts/check-node-package.mjs
import { execFileSync } from 'node:child_process'
import {
  copyFileSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'

const PACKAGE = 'fastyaml-rs'
const root = join(dirname(fileURLToPath(import.meta.url)), '..')
const packageDir = join(root, 'nodejs')
const consumer = mkdtempSync(join(tmpdir(), 'fastyaml-consumer-'))

function run(command, args, cwd) {
  return execFileSync(command, args, { cwd, encoding: 'utf8', stdio: ['ignore', 'pipe', 'inherit'] })
}

function pack() {
  const licenses = ['LICENSE-MIT', 'LICENSE-APACHE']
  const copied = licenses.filter((name) => !existsSync(join(packageDir, name)))
  for (const name of copied) copyFileSync(join(root, name), join(packageDir, name))
  try {
    const out = run(
      'npm',
      ['pack', '--ignore-scripts', '--json', '--pack-destination', consumer],
      packageDir,
    )
    const [{ filename, files }] = JSON.parse(out)
    const packed = new Set(files.map((file) => file.path))
    for (const required of [...licenses, 'main.js', 'index.js', 'index.d.ts', 'README.md']) {
      if (!packed.has(required)) throw new Error(`${required} is missing from the tarball`)
    }
    if (![...packed].some((path) => path.endsWith('.node'))) {
      throw new Error('no native binary in the tarball: build the addon first')
    }
    return join(consumer, filename)
  } finally {
    for (const name of copied) rmSync(join(packageDir, name))
  }
}

function install(tarball) {
  const modules = join(consumer, 'node_modules')
  const target = join(modules, PACKAGE)
  mkdirSync(target, { recursive: true })
  run('tar', ['-xzf', tarball, '-C', target, '--strip-components=1'], consumer)
  mkdirSync(join(modules, '@types'))
  // The type checker and Node typings come from the locked install of the package itself.
  for (const name of ['typescript', '@types/node']) {
    symlinkSync(join(packageDir, 'node_modules', name), join(modules, name), 'junction')
  }
  writeFileSync(join(consumer, 'package.json'), '{ "type": "module", "private": true }\n')
}

/** README code blocks that are runnable usage, each completed with the imports it omits. */
function readmeExamples(exportNames) {
  const readme = readFileSync(join(consumer, 'node_modules', PACKAGE, 'README.md'), 'utf8')
  const blocks = [...readme.matchAll(/^```(?:typescript|javascript|ts|js)\n([\s\S]*?)^```$/gm)]
  return blocks
    .map(([, source]) => source)
    .filter((source) => !/^\s*(interface|type) /.test(source))
    .map((source) => {
      if (/^import /m.test(source)) return source
      const used = exportNames.filter((name) => new RegExp(`\\b${name}\\b`).test(source))
      return `import { ${used.join(', ')} } from '${PACKAGE}'\n${source}`
    })
}

// Inputs the README examples refer to without defining them.
const placeholders = {
  data: { name: 'fast-yaml', features: ['fast'] },
  deepYaml: 'a: {b: 1}\n',
  aliasHeavyYaml: 'a: &x [1]\nb: *x\n',
  bigRootFlowJson: '{"a": [1, 2]}',
}

function writeExamples(examples) {
  const declarations = Object.entries(placeholders)
    .map(([name, value]) => {
      const type = typeof value === 'string' ? 'string' : 'Record<string, unknown>'
      return `declare const ${name}: ${type}`
    })
    .join('\n')
  writeFileSync(join(consumer, 'placeholders.d.ts'), `${declarations}\n`)
  writeFileSync(
    join(consumer, 'placeholders.mjs'),
    `Object.assign(globalThis, ${JSON.stringify(placeholders)})\n`,
  )
  mkdirSync(join(consumer, 'project'))
  const configs = ['config.yaml', 'config1.yaml', 'config2.yaml', 'config3.yaml']
  for (const name of [...configs, 'project/a.yaml', 'other.yaml']) {
    writeFileSync(join(consumer, name), 'name:   fast-yaml\n')
  }
  return examples.map((source, index) => {
    const file = `example-${index + 1}.ts`
    // Blocks reuse names such as `data`; an export keeps every file a module of its own.
    writeFileSync(join(consumer, file), `${source}\nexport {}\n`)
    return file
  })
}

function writeDeclarationCheck() {
  const source = readFileSync(join(packageDir, '__test__', 'consumer.types.ts'), 'utf8')
  writeFileSync(join(consumer, 'declarations.ts'), source.replace("'../index'", `'${PACKAGE}'`))
  return 'declarations.ts'
}

function typeCheck(files) {
  const tsc = join(consumer, 'node_modules', 'typescript', 'bin', 'tsc')
  const resolutions = [
    ['nodenext', 'nodenext'],
    ['esnext', 'bundler'],
  ]
  for (const [module, resolution] of resolutions) {
    const flags = ['--ignoreConfig', '--noEmit', '--strict', '--isolatedModules']
    flags.push('--skipLibCheck', 'false', '--target', 'es2022', '--types', 'node')
    flags.push('--module', module, '--moduleResolution', resolution)
    try {
      run(process.execPath, [tsc, ...flags, 'placeholders.d.ts', ...files], consumer)
    } catch (error) {
      throw new Error(`tsc (${resolution}) failed:\n${error.stdout}`, { cause: error })
    }
    console.log(`type check passed: moduleResolution ${resolution}`)
  }
}

try {
  install(pack())
  const exportNames = Object.keys(
    JSON.parse(
      run(
        process.execPath,
        ['-p', `JSON.stringify(Object.fromEntries(Object.keys(require('${PACKAGE}')).map((k) => [k, 1])))`],
        consumer,
      ),
    ),
  )
  const examples = writeExamples(readmeExamples(exportNames))
  if (examples.length === 0) throw new Error('no runnable examples found in README.md')
  typeCheck([...examples, writeDeclarationCheck()])
  for (const file of examples) {
    run(process.execPath, ['--import', './placeholders.mjs', file], consumer)
    console.log(`ran ${file}`)
  }
} finally {
  rmSync(consumer, { recursive: true, force: true })
}
