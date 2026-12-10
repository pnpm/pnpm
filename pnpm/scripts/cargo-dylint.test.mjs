import assert from 'node:assert/strict'
import { spawnSync } from 'node:child_process'
import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import process from 'node:process'
import { test } from 'node:test'
import { fileURLToPath } from 'node:url'

const SCRIPT = path.join(path.dirname(fileURLToPath(import.meta.url)), 'cargo-dylint.mjs')

function stubDirs (context, layout) {
  const root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), 'pnpm-cargo-dylint-')))
  context.after(() => fs.rmSync(root, { recursive: true, force: true }))
  const record = path.join(root, 'invocations')
  const script = path.join(root, 'pnpm/scripts/cargo-dylint.mjs')
  fs.mkdirSync(path.dirname(script), { recursive: true })
  fs.copyFileSync(SCRIPT, script)
  const dirs = {}
  for (const [dir, names] of Object.entries(layout)) {
    dirs[dir] = path.join(root, dir === 'tools' ? '.config/tools/node_modules/.bin' : dir)
    fs.mkdirSync(dirs[dir], { recursive: true })
    for (const name of names) {
      fs.writeFileSync(
        path.join(dirs[dir], name),
        `#!/bin/sh\necho "${dir}/${name} $* PATH=$PATH" >> '${record}'\n`,
        { mode: 0o755 }
      )
    }
  }
  return { dirs, record, script }
}

function runHelper (script, searchPath, { env = {}, cwd } = {}) {
  return spawnSync(process.execPath, [script, '--all'], {
    cwd,
    encoding: 'utf8',
    env: {
      PATH: [...searchPath, '/usr/bin', '/bin'].join(path.delimiter),
      CARGO_HOME: path.resolve(script, '../../../no-cargo-home'),
      ...env,
    },
  })
}

test('runs the cargo beside rustup, ahead of a toolchain cargo earlier on PATH', { skip: process.platform === 'win32' }, (context) => {
  const { dirs, record, script } = stubDirs(context, {
    toolchain: ['cargo'],
    rustupOnly: ['rustup'],
    proxies: ['rustup', 'cargo'],
  })

  const result = runHelper(script, [dirs.toolchain, dirs.rustupOnly, dirs.proxies])

  assert.equal(result.status, 0, result.stderr)
  const [invocation, ...rest] = fs.readFileSync(record, 'utf8').trim().split('\n')
  assert.deepEqual(rest, [])
  assert.ok(invocation.startsWith('proxies/cargo dylint --all PATH='), invocation)
  assert.equal(invocation.split('PATH=')[1].split(path.delimiter)[0], dirs.proxies)
})

test('runs cargo-dylint directly without a directory that holds both rustup and cargo', { skip: process.platform === 'win32' }, (context) => {
  const { dirs, record, script } = stubDirs(context, {
    toolchain: ['cargo'],
    rustupOnly: ['rustup'],
    global: ['cargo-dylint'],
  })

  const result = runHelper(script, [dirs.toolchain, dirs.rustupOnly, dirs.global])

  assert.equal(result.status, 0, result.stderr)
  const invocations = fs.readFileSync(record, 'utf8').trim().split('\n')
  assert.equal(invocations.length, 1)
  assert.ok(invocations[0].startsWith('global/cargo-dylint dylint --all PATH='), invocations[0])
})

test('fails when neither the rustup proxies nor cargo-dylint are on PATH', { skip: process.platform === 'win32' }, (context) => {
  const { dirs, record, script } = stubDirs(context, {
    toolchain: ['cargo'],
    rustupOnly: ['rustup'],
  })

  const result = runHelper(script, [dirs.toolchain, dirs.rustupOnly])

  assert.equal(result.status, 1)
  assert.match(result.stderr, /cargo-dylint is not on PATH/)
  assert.equal(fs.existsSync(record), false)
})

test('puts the checkout tools ahead of the rustup proxies and their older cargo-dylint', { skip: process.platform === 'win32' }, (context) => {
  const { dirs, record, script } = stubDirs(context, {
    tools: ['cargo-dylint', 'dylint-link'],
    proxies: ['rustup', 'cargo', 'cargo-dylint', 'dylint-link'],
  })

  const result = runHelper(script, [dirs.proxies])

  assert.equal(result.status, 0, result.stderr)
  const [invocation] = fs.readFileSync(record, 'utf8').trim().split('\n')
  assert.ok(invocation.startsWith('proxies/cargo dylint --all PATH='), invocation)
  assert.deepEqual(invocation.split('PATH=')[1].split(path.delimiter).slice(0, 2), [dirs.tools, dirs.proxies])
})

test('finds cargo-dylint among the checkout tools when it is not on PATH', { skip: process.platform === 'win32' }, (context) => {
  const { dirs, record, script } = stubDirs(context, {
    tools: ['cargo-dylint'],
    toolchain: ['cargo'],
  })

  const result = runHelper(script, [dirs.toolchain])

  assert.equal(result.status, 0, result.stderr)
  const [invocation] = fs.readFileSync(record, 'utf8').trim().split('\n')
  assert.ok(invocation.startsWith('tools/cargo-dylint dylint --all PATH='), invocation)
})

test('puts the Cargo home bin directory after the checkout tools when PATH lacks it', { skip: process.platform === 'win32' }, (context) => {
  const { dirs, record, script } = stubDirs(context, {
    tools: ['cargo-dylint'],
    proxies: ['rustup', 'cargo'],
    cargoHome: [],
  })
  const cargoHomeBin = path.join(dirs.cargoHome, 'bin')

  const result = runHelper(script, [dirs.proxies], { env: { CARGO_HOME: dirs.cargoHome } })

  assert.equal(result.status, 0, result.stderr)
  const [invocation] = fs.readFileSync(record, 'utf8').trim().split('\n')
  const searchPath = invocation.split('PATH=')[1].split(path.delimiter)
  assert.equal(searchPath[0], dirs.tools)
  assert.equal(searchPath.at(-1), cargoHomeBin)
})

test('resolves a relative CARGO_HOME against the working directory without normalizing it', { skip: process.platform === 'win32' }, (context) => {
  const { dirs, record, script } = stubDirs(context, {
    proxies: ['rustup', 'cargo'],
    work: [],
  })

  const result = runHelper(script, [dirs.proxies], { env: { CARGO_HOME: 'nested/../cargo-home' }, cwd: dirs.work })

  assert.equal(result.status, 0, result.stderr)
  const [invocation] = fs.readFileSync(record, 'utf8').trim().split('\n')
  assert.equal(invocation.split('PATH=')[1].split(path.delimiter).at(-1), `${dirs.work}/nested/../cargo-home/bin`)
})

test('treats an empty CARGO_HOME as unset', { skip: process.platform === 'win32' }, (context) => {
  const { dirs, record, script } = stubDirs(context, {
    proxies: ['rustup', 'cargo'],
    home: [],
  })

  const result = runHelper(script, [dirs.proxies], { env: { CARGO_HOME: '', HOME: dirs.home } })

  assert.equal(result.status, 0, result.stderr)
  const [invocation] = fs.readFileSync(record, 'utf8').trim().split('\n')
  assert.equal(invocation.split('PATH=')[1].split(path.delimiter).at(-1), path.join(dirs.home, '.cargo', 'bin'))
})
