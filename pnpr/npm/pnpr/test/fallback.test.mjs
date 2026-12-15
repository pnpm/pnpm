import assert from 'node:assert/strict'
import { spawnSync } from 'node:child_process'
import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import process from 'node:process'
import { test } from 'node:test'
import { fileURLToPath } from 'node:url'
import { getBinCandidates } from '../install.js'

const pnprNpmDir = path.resolve(fileURLToPath(import.meta.url), '../..')
const binPnpr = path.join(pnprNpmDir, 'bin/pnpr')
const binPnprMjs = path.join(pnprNpmDir, 'bin/pnpr.mjs')

test('bin/pnpr and bin/pnpr.mjs fail gracefully when native binary is missing', () => {
  const resultSh = spawnSync('sh', [binPnpr], { encoding: 'utf8' })
  assert.equal(resultSh.status, 1)
  assert.match(resultSh.stderr, /has no native binary installed for this platform/)

  const resultNode = spawnSync(process.execPath, [binPnprMjs], { encoding: 'utf8' })
  assert.equal(resultNode.status, 1)
  assert.match(resultNode.stderr, /has no native binary installed for this platform/)
})

test('bin/pnpr spawns native binary when candidate is found', (t) => {
  const candidates = getBinCandidates()
  if (candidates.length === 0) return

  const candidate = candidates[0]
  const targetDir = path.join(pnprNpmDir, 'node_modules', path.dirname(candidate))
  const targetFile = path.join(pnprNpmDir, 'node_modules', candidate)

  assert.ok(!fs.existsSync(targetDir), `${targetDir} already exists`)
  fs.mkdirSync(targetDir, { recursive: true })
  fs.writeFileSync(path.join(targetDir, 'package.json'), JSON.stringify({ name: path.dirname(candidate) }))
  fs.writeFileSync(targetFile, '#!/bin/sh\necho "mock pnpr running: $*"')
  fs.chmodSync(targetFile, 0o755)

  t.after(() => {
    fs.rmSync(targetDir, { recursive: true, force: true })
  })

  const result = spawnSync('sh', [binPnpr, 'serve', '--port', '1234'], { encoding: 'utf8' })
  assert.equal(result.status, 0)
  assert.match(result.stdout, /mock pnpr running: serve --port 1234/)
})

const NO_SH = process.platform === 'win32' && 'Windows has no sh'
const NODE_DIR = path.dirname(process.execPath)

// pnpm's launcher is the reference: a fix to its walk has to reach this one too.
test('bin/pnpr walks symlinks the same way as the pnpm launcher', () => {
  const pnpmLauncher = path.resolve(pnprNpmDir, '../../../pnpm/npm/pnpm/pnpm')
  assert.equal(extractWalk(binPnpr), extractWalk(pnpmLauncher))
})

// A dependency's bins come before the system directories on PATH, so a
// readlink or dirname taken from there could send the call to another pnpr.mjs.
test('bin/pnpr does not use a readlink or dirname from the caller\'s PATH', { skip: NO_SH }, (t) => {
  const dir = createFixture(t)
  const hijackDir = path.join(dir, 'hijack')
  writeFile(path.join(hijackDir, 'pnpr.mjs'), 'console.log("hijacked")\n')
  const decoyDir = path.join(dir, 'node_modules', '.bin')
  writeDecoy(path.join(decoyDir, 'readlink'), path.join(hijackDir, 'pnpr'))
  writeDecoy(path.join(decoyDir, 'dirname'), hijackDir)
  const link = path.join(dir, 'pnpr-link')
  fs.symlinkSync(path.join('wrapper', 'bin', 'pnpr'), link)

  fs.cpSync(decoyDir, path.join(dir, 'decoy'), { recursive: true })

  for (const entry of [decoyDir, path.join(dir, 'decoy')]) {
    const result = spawnSync('sh', [link, 'serve'], {
      encoding: 'utf8',
      env: { ...process.env, PATH: [entry, NODE_DIR, '/usr/bin', '/bin'].join(':') },
    })
    assert.equal(result.status, 0, result.stderr)
    assert.equal(result.stdout, 'entry: serve\n', `helpers came from the PATH entry ${entry}`)
  }
})

// No host lacks a system readlink, so `command -p` is rewritten to search PATH,
// and the readlink there answers with a symlink to itself.
test('bin/pnpr stops walking a symlink cycle', { skip: NO_SH }, (t) => {
  const dir = createFixture(t)
  const launcher = path.join(dir, 'wrapper', 'bin', 'pnpr')
  fs.writeFileSync(launcher, fs.readFileSync(launcher, 'utf8')
    .replaceAll('[ -x "/usr/bin/', '[ -x "/nonexistent/')
    .replaceAll('[ -x "/bin/', '[ -x "/nonexistent/')
    .replaceAll('command -p ', 'command '))
  const loop = path.join(dir, 'loop')
  fs.symlinkSync(loop, loop)
  const decoyDir = path.join(dir, 'decoy')
  writeDecoy(path.join(decoyDir, 'readlink'), loop)
  const link = path.join(dir, 'pnpr-link')
  fs.symlinkSync(launcher, link)

  const result = spawnSync('sh', [link, 'serve'], {
    encoding: 'utf8',
    env: { ...process.env, PATH: [decoyDir, NODE_DIR, '/usr/bin', '/bin'].join(':') },
    timeout: 30_000,
  })
  assert.equal(result.status, 1, result.stderr)
  assert.match(result.stderr, /could not resolve .* to a regular file within 40 symlink hops/)
})

/** The symlink walk of an sh launcher, without its comments. */
function extractWalk (launcher) {
  const script = fs.readFileSync(launcher, 'utf8')
  const start = script.indexOf('\ncaller_path_set=')
  const end = script.indexOf('; else unset PATH; fi\n', start)
  assert.ok(start >= 0 && end > start, `${launcher} has no symlink walk`)
  return script.slice(start, end).split('\n').filter((line) => !line.trimStart().startsWith('#')).join('\n')
}

/**
 * A temporary directory holding `wrapper/bin/pnpr` and a stand-in `pnpr.mjs`
 * that prints `entry:` and its arguments.
 */
function createFixture (t) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'pnpr launcher '))
  t.after(() => fs.rmSync(dir, { force: true, recursive: true }))
  const binDir = path.join(dir, 'wrapper', 'bin')
  writeFile(path.join(binDir, 'pnpr'), fs.readFileSync(binPnpr, 'utf8'))
  writeFile(path.join(binDir, 'pnpr.mjs'), 'console.log(["entry:", ...process.argv.slice(2)].join(" "))\n')
  return dir
}

function writeDecoy (file, answer) {
  writeFile(file, `#!/bin/sh\necho "${answer}"\n`)
}

function writeFile (file, content) {
  fs.mkdirSync(path.dirname(file), { recursive: true })
  fs.writeFileSync(file, content)
  fs.chmodSync(file, 0o755)
}
