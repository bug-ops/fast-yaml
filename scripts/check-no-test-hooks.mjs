// Refuses to publish a package whose bundled binaries were built with `--features test-panic`.
// Run by `prepublishOnly` from nodejs/; reads bytes, so binaries of other platforms are checked too.
import { existsSync, readFileSync } from 'node:fs'

// The panic message of the test-only exports in nodejs/src/lib.rs.
const MARKER = 'test-panic: intentional'

const { files } = JSON.parse(readFileSync('package.json', 'utf8'))
const tainted = files
  .filter((file) => file.endsWith('.node') && existsSync(file))
  .filter((file) => readFileSync(file).includes(MARKER))

if (tainted.length > 0) {
  console.error(`test-only hooks found in ${tainted.join(', ')}: rebuild with \`pnpm run build\``)
  process.exit(1)
}
