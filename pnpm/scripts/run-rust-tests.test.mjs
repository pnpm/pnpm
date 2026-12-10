import assert from 'node:assert/strict'
import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import { test } from 'node:test'
import { runRustTests } from './run-rust-tests.mjs'

// Records each spawn. `cargo fetch` exits with `fetchStatus`, and every other
// command with `status`.
function recordingSpawn (status = 0, fetchStatus = 0) {
  const calls = []
  return {
    calls,
    spawn (command, args, options) {
      const { env } = options
      calls.push({
        command,
        args,
        env,
        cacheDirExisted: fs.existsSync(env.XDG_CACHE_HOME),
        configDirExisted: fs.existsSync(env.XDG_CONFIG_HOME),
        runtimeDirExisted: fs.existsSync(env.XDG_RUNTIME_DIR),
      })
      return { status: args[0] === 'fetch' ? fetchStatus : status }
    },
  }
}

function testRun (calls) {
  return calls.find((call) => call.args[0] === 'nextest')
}

test('runs nextest with cache, config, and runtime directories of its own, removed afterwards', () => {
  const { calls, spawn } = recordingSpawn(3)
  const env = { PATH: '/bin', XDG_CACHE_HOME: '/home/user/.cache', XDG_CONFIG_HOME: '/home/user/.config', XDG_RUNTIME_DIR: '/run/user/1000' }

  assert.equal(runRustTests(['-p', 'pnpm-config'], { spawn, env }), 3)

  assert.equal(calls.length, 2)
  const [fetch, call] = calls
  assert.deepEqual([fetch.command, ...fetch.args], ['cargo', 'fetch'])
  assert.equal(call.command, 'cargo')
  assert.deepEqual(call.args, ['nextest', 'run', '-p', 'pnpm-config'])
  assert.notEqual(call.env.XDG_CACHE_HOME, env.XDG_CACHE_HOME)
  assert.notEqual(call.env.XDG_CONFIG_HOME, env.XDG_CONFIG_HOME)
  assert.notEqual(call.env.XDG_RUNTIME_DIR, env.XDG_RUNTIME_DIR)
  assert.ok(call.cacheDirExisted, 'the cache directory exists while the tests run')
  assert.ok(call.configDirExisted, 'the config directory exists while the tests run')
  assert.ok(call.runtimeDirExisted, 'the runtime directory exists while the tests run')
  assert.ok(!fs.existsSync(call.env.XDG_CACHE_HOME), 'the cache directory is removed after the run')
  assert.ok(!fs.existsSync(call.env.XDG_CONFIG_HOME), 'the config directory is removed after the run')
  assert.ok(!fs.existsSync(call.env.XDG_RUNTIME_DIR), 'the runtime directory is removed after the run')
})

test('fetches with the proxy variables and runs the tests without them', () => {
  const { calls, spawn } = recordingSpawn()
  const proxies = { HTTPS_PROXY: 'http://proxy.test', http_proxy: 'http://proxy.test', NO_PROXY: 'localhost', PROXY: 'http://proxy.test' }

  runRustTests([], { spawn, env: { HOME: '/home/user', ...proxies } })

  const [fetch, run] = calls
  for (const [name, value] of Object.entries(proxies)) {
    assert.equal(fetch.env[name], value, `cargo fetch gets ${name}`)
    assert.ok(!(name in run.env), `the tests do not get ${name}`)
  }
  assert.equal(run.env.HOME, '/home/user')
})

test('passes the lockfile flag and the cargo configuration to the fetch', () => {
  const { calls, spawn } = recordingSpawn()
  const args = ['--locked', '--config', 'http.proxy="http://a.test"', '--config=net.retry=1', '--no-fail-fast', '-p', 'pnpm-config']

  runRustTests(args, { spawn, env: {} })

  assert.deepEqual(calls[0].args, ['fetch', '--locked', '--config', 'http.proxy="http://a.test"', '--config=net.retry=1'])
  assert.deepEqual(testRun(calls).args, ['nextest', 'run', ...args])
})

test('fetches nothing for an offline run', () => {
  for (const flag of ['--offline', '--frozen']) {
    const { calls, spawn } = recordingSpawn()

    runRustTests([flag], { spawn, env: {} })

    assert.deepEqual(calls.map((call) => call.args[0]), ['nextest'], flag)
  }
})

test('runs the tests when the fetch fails', () => {
  const { calls, spawn } = recordingSpawn(0, 101)

  assert.equal(runRustTests([], { spawn, env: {} }), 0)
  assert.notEqual(testRun(calls), undefined)
})

test('drops npm and pnpm configuration from the environment', () => {
  const { calls, spawn } = recordingSpawn()
  const env = { HOME: '/home/user', npm_config_registry: 'https://example.test', PNPM_CONFIG_STORE_DIR: '/store' }

  runRustTests([], { spawn, env })

  const { env: passed } = testRun(calls)
  assert.equal(passed.npm_config_registry, undefined)
  assert.equal(passed.PNPM_CONFIG_STORE_DIR, undefined)
  assert.equal(passed.PNPM_CONFIG_CI, 'false')
  assert.equal(passed.PNPM_CONFIG_UPDATE_NOTIFIER, 'false')
  assert.equal(passed.HOME, '/home/user')
})

test('puts the tools of .config/tools first on PATH', () => {
  const { calls, spawn } = recordingSpawn()
  runRustTests([], { spawn, env: { Path: '/bin' } })

  const call = testRun(calls)
  assert.equal(call.env.PATH, undefined)
  const [first, ...rest] = call.env.Path.split(path.delimiter)
  assert.equal(first, path.resolve(import.meta.dirname, '../../.config/tools/node_modules/.bin'))
  assert.deepEqual(rest, ['/bin'])
})

test('gives the tests an absolute runtime directory when the temporary directory is relative', (t) => {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'run-rust-tests-'))
  t.after(() => fs.rmSync(tmp, { recursive: true, force: true }))
  t.mock.method(os, 'tmpdir', () => path.relative(process.cwd(), tmp))
  const { calls, spawn } = recordingSpawn()

  runRustTests(['--offline'], { spawn, env: {} })

  assert.ok(path.isAbsolute(testRun(calls).env.XDG_RUNTIME_DIR))
})
