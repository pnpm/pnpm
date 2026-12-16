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

// A shim generated from a shebang keeps that interpreter after install.js puts
// the native binary at this path.
test('bin/pnpr is shebang-less', () => {
  assert.doesNotMatch(fs.readFileSync(binPnpr, 'utf8'), /^#!/)
})

// Windows bin shims run the extensionless bin, which cmd.exe resolves to the
// `.cmd` beside it.
test('bin/pnpr has a published .cmd placeholder', () => {
  const manifest = JSON.parse(fs.readFileSync(path.join(pnprNpmDir, 'package.json'), 'utf8'))
  assert.equal(manifest.bin, 'bin/pnpr')
  assert.ok(manifest.files.includes('bin/pnpr.cmd'), 'bin/pnpr.cmd must be in package.json#files')
  assert.ok(fs.existsSync(path.join(pnprNpmDir, 'bin/pnpr.cmd')), 'bin/pnpr.cmd must exist')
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

// With no system readlink, the readlink on PATH answers with a symlink to itself.
test('bin/pnpr stops walking a symlink cycle', { skip: NO_SH }, (t) => {
  const dir = createFixture(t)
  const launcher = path.join(dir, 'wrapper', 'bin', 'pnpr')
  fs.writeFileSync(launcher, withoutSystemHelpers(fs.readFileSync(launcher, 'utf8')))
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

// The default path `command -p` searches can lack readlink, as inside a Nix
// build sandbox. No test host is set up that way, so `command -p` is rewritten
// to search a directory that does not exist, and the helper comes from PATH.
test('bin/pnpr does not use a readlink from a node_modules or relative PATH entry when the system has none', { skip: NO_SH }, (t) => {
  const dir = createFixture(t)
  const launcher = path.join(dir, 'wrapper', 'bin', 'pnpr')
  fs.writeFileSync(launcher, withoutSystemHelpers(fs.readFileSync(launcher, 'utf8')))
  const hijackDir = path.join(dir, 'hijack')
  writeFile(path.join(hijackDir, 'pnpr'), '')
  writeFile(path.join(hijackDir, 'pnpr.mjs'), 'console.log("hijacked")\n')
  const decoyDir = path.join(dir, 'proj', 'node_modules', '.bin')
  writeDecoy(path.join(decoyDir, 'readlink'), path.join(hijackDir, 'pnpr'))
  const link = path.join(dir, 'pnpr-link')
  fs.symlinkSync(path.join('wrapper', 'bin', 'pnpr'), link)

  for (const [entry, cwd] of [[decoyDir], ['.bin', path.dirname(decoyDir)]]) {
    const result = spawnSync('sh', [link, 'serve'], {
      cwd,
      encoding: 'utf8',
      env: { ...process.env, PATH: [entry, NODE_DIR, '/usr/bin', '/bin'].join(':') },
    })
    assert.equal(result.status, 0, result.stderr)
    assert.equal(result.stdout, 'entry: serve\n', `readlink came from the PATH entry ${entry}`)
  }
})

test('bin/pnpr runs from a native Windows $0', { skip: NO_SH }, (t) => {
  const dir = createFixture(t)
  const arg0 = 'C:\\proj\\pnpr'
  writeFile(path.join(dir, arg0), fs.readFileSync(binPnpr, 'utf8'))
  writeFile(path.join(dir, 'C:', 'proj', 'pnpr'), '')
  writeFile(path.join(dir, 'C:', 'proj', 'pnpr.mjs'), 'console.log("native")\n')

  const result = spawnSync('sh', [arg0, 'serve'], { cwd: dir, encoding: 'utf8' })
  assert.equal(result.status, 0, result.stderr)
  assert.equal(result.stdout, 'native\n')
})

// node is a Windows program under MSYS and Cygwin. The launcher reads its
// system name from a fixture file here, and a stand-in cygpath maps the entry
// point to a script that reports it ran.
test('bin/pnpr hands node the entry point through cygpath -w under MSYS', { skip: NO_SH }, (t) => {
  const dir = createFixture(t)
  const launcher = path.join(dir, 'wrapper', 'bin', 'pnpr')
  const procVersion = path.join(dir, 'proc-version')
  fs.writeFileSync(procVersion, 'MINGW64_NT-10.0-26100 version 3.5.4\n')
  const source = fs.readFileSync(launcher, 'utf8')
  assert.ok(source.includes('< /proc/version'), 'precondition: the launcher reads /proc/version')
  fs.writeFileSync(launcher, source.replace('< /proc/version', `< "${procVersion}"`))
  const converted = path.join(dir, 'converted.mjs')
  writeFile(converted, 'console.log(["converted:", ...process.argv.slice(2)].join(" "))\n')
  const cygpathArgs = path.join(dir, 'cygpath-args')
  const helperDir = path.join(dir, 'helpers')
  writeFile(path.join(helperDir, 'cygpath'), `#!/bin/sh\nprintf '%s\\n' "$*" > "${cygpathArgs}"\necho "${converted}"\n`)

  const result = spawnSync('sh', [launcher, 'serve'], {
    encoding: 'utf8',
    env: { ...process.env, PATH: [helperDir, NODE_DIR, '/usr/bin', '/bin'].join(':') },
  })
  assert.equal(result.status, 0, result.stderr)
  assert.equal(result.stdout, 'converted: serve\n')
  assert.equal(fs.readFileSync(cygpathArgs, 'utf8'), `-w ${path.join(dir, 'wrapper', 'bin', 'pnpr.mjs')}\n`)
})

/** Rewrite a launcher so it finds no helper in the system default path. */
function withoutSystemHelpers (source) {
  return source
    .replaceAll('[ -x "/usr/bin/', '[ -x "/nonexistent/')
    .replaceAll('[ -x "/bin/', '[ -x "/nonexistent/')
    .replaceAll('command -p ', 'PATH=/nonexistent command ')
}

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

// A project the wrapper sits under can hold anything under the platform
// package's name; only what was installed with the wrapper is its binary.
test('bin/pnpr.mjs runs the platform package installed next to the wrapper, not one in an ancestor node_modules', { skip: process.platform === 'win32' }, (t) => {
  const candidates = getBinCandidates()
  if (candidates.length === 0) return

  const root = createTempDir(t)
  const installParent = path.join(root, 'node_modules/tool/node_modules')
  const entry = copyWrapper(path.join(installParent, '@pnpm/pnpr'))
  writeMockBinary(path.join(root, 'node_modules', candidates[0]), 'ancestor binary')
  assertNoBinary(entry, /ancestor binary/)

  writeMockBinary(path.join(installParent, candidates[0]), 'own binary')
  assertRunsBinary(entry, /own binary/)
})

test('bin/pnpr.mjs installed under an unscoped alias looks only in the node_modules that holds it', { skip: process.platform === 'win32' }, (t) => {
  const candidates = getBinCandidates()
  if (candidates.length === 0) return

  const root = createTempDir(t)
  const entry = copyWrapper(path.join(root, 'node_modules/pnpr-alias'))
  writeMockBinary(path.join(root, candidates[0]), 'binary outside node_modules')
  assertNoBinary(entry, /binary outside node_modules/)

  writeMockBinary(path.join(root, 'node_modules', candidates[0]), 'own binary')
  assertRunsBinary(entry, /own binary/)
})

function createTempDir (t) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'pnpr-wrapper-'))
  t.after(() => {
    fs.rmSync(dir, { recursive: true, force: true })
  })
  return dir
}

/** Copy the wrapper's runtime files to `wrapperDir`; returns its fallback entry. */
function copyWrapper (wrapperDir) {
  fs.mkdirSync(path.join(wrapperDir, 'bin'), { recursive: true })
  for (const file of ['package.json', 'install.js', 'bin/pnpr.mjs']) {
    fs.copyFileSync(path.join(pnprNpmDir, file), path.join(wrapperDir, file))
  }
  return path.join(wrapperDir, 'bin/pnpr.mjs')
}

function assertNoBinary (entry, decoyOutput) {
  const result = spawnSync(process.execPath, [entry], { encoding: 'utf8' })
  assert.equal(result.status, 1)
  assert.match(result.stderr, /has no native binary installed for this platform/)
  assert.doesNotMatch(result.stdout, decoyOutput)
}

function assertRunsBinary (entry, expectedOutput) {
  const result = spawnSync(process.execPath, [entry], { encoding: 'utf8' })
  assert.equal(result.status, 0)
  assert.match(result.stdout, expectedOutput)
}

function writeMockBinary (binPath, answer) {
  fs.mkdirSync(path.dirname(binPath), { recursive: true })
  fs.writeFileSync(binPath, `#!/bin/sh\necho "${answer}"\n`)
  fs.chmodSync(binPath, 0o755)
}
