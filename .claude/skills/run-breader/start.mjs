// Starts the test build of Book Reader on data of its own, away from the
// reader's running app, clouds and catalogs. See SKILL.md beside this file.
//   node start.mjs <data folder> [book] [--with folder,tools] [--store <folder>] [--exe <copy of a test build>]
import { spawn } from 'node:child_process'
import { copyFileSync, existsSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from 'node:fs'
import { basename, join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'
import { parseArgs } from 'node:util'

const root = fileURLToPath(new URL('../../../', import.meta.url))
// The modules a test may turn on. The others reach the logins every copy
// shares, the network or the registry.
const ALLOWED = ['folder', 'organize', 'progress-sync', 'tools']

/** Says why the copy can't be started, and stops. */
function fail(message) {
  console.error(message)
  process.exit(1)
}

const { values, positionals } = parseArgs({ allowPositionals: true, options: { with: { type: 'string', default: '' }, store: { type: 'string' }, exe: { type: 'string' } } })
const exe = resolve(values.exe ?? join(root, 'src-tauri/target/fast/breader.exe'))
const [folder, book] = positionals
if (!folder) fail('Usage: node start.mjs <data folder> [book] [--with folder,tools] [--store <folder>] [--exe <copy of a test build>]')

const wanted = values.with.split(',').filter(Boolean)
if (values.store) wanted.push('folder', 'progress-sync')
const refused = wanted.filter((name) => !ALLOWED.includes(name))
if (refused.length) fail(`Not for a test copy: ${refused.join(', ')}. Allowed: ${ALLOWED.join(', ')}`)

const { identifier } = JSON.parse(readFileSync(new URL('test.conf.json', import.meta.url), 'utf8'))
if (!existsSync(exe)) fail(`No test build at ${exe}: build it first, see SKILL.md`)
if (!readFileSync(exe).includes(identifier)) fail(`${exe} is not a test build: its identifier isn't ${identifier}`)
if (book && !existsSync(book)) fail(`No book at ${book}`)

// Read from the source, so that a module added later starts turned off.
const source = readFileSync(join(root, 'src-tauri/src/modules.rs'), 'utf8')
const capabilities = [...source.matchAll(/pub const \w+: &str = "capability:([\w-]+)"/g)].map((match) => match[1])
// One missed here would stay on.
if (!capabilities.length || capabilities.length !== source.split('"capability:').length - 1) fail("Can't read the modules in modules.rs: has it changed?")

const off = capabilities.filter((name) => !wanted.includes(name)).map((name) => `capability:${name}`)

const dir = resolve(folder)
const file = join(dir, 'breader.json')
// Marks a folder this script made, so it never takes one with real data.
const mark = join(dir, 'test-copy')
if (existsSync(file) && !existsSync(mark)) fail(`${file} wasn't made by this script: use another folder`)
const state = existsSync(file) ? JSON.parse(readFileSync(file, 'utf8')) : {}
if (state.sources?.length) fail(`${file} has catalogs in it: use another folder`)
state.settings = { ...state.settings, disabledModules: off }
// Without one the app offers the library of the maintainer's own fast build.
state.library ??= join(dir, 'lib')
mkdirSync(state.library, { recursive: true })
if (values.store) {
  const shared = resolve(values.store)
  mkdirSync(shared, { recursive: true })
  // Marks the folder as a test one, so that a real sync folder is never taken.
  // It is an empty list of books (BookManifest in cloud.rs), as the app
  // uploads no library book to a store without one: a bug, ticket 033.
  const list = join(shared, 'books-0000000000000000.json')
  if (!existsSync(list)) {
    if (readdirSync(shared).length) fail(`${shared} has files that aren't from a test: use another folder`)
    writeFileSync(list, '{"version":1,"books":{}}')
  }
  // As Settings > Sync keeps the folder it connects.
  state.syncStores = { ...state.syncStores, folder: shared }
}
writeFileSync(mark, '')
writeFileSync(file, JSON.stringify(state, null, 2))

const args = ['--data-dir', dir]
if (book) {
  // A copy, as the app can move an opened book into its library.
  const copy = join(dir, basename(book))
  copyFileSync(book, copy)
  args.push(copy)
}
const app = spawn(exe, args, { detached: true, stdio: 'ignore' })
app.on('error', (error) => fail(`Can't start ${exe}: ${error.message}`))
app.on('exit', () => fail('The copy closed at once: another test copy is running and took the launch. Stop that one first.'))
setTimeout(() => {
  console.log(`Running, process ${app.pid}, data in ${dir}\nOff: ${off.join(', ')}`)
  process.exit(0)
}, 3000)
