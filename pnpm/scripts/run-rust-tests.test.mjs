import assert from 'node:assert/strict'
import fs from 'node:fs'
import path from 'node:path'
import { test } from 'node:test'
import { runRustTests } from './run-rust-tests.mjs'

function recordingSpawn (status = 0) {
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
      })
      return { status }
    },
  }
}

test('runs nextest with a cache and a config directory of its own, removed afterwards', () => {
  const { calls, spawn } = recordingSpawn(3)
  const env = { PATH: '/bin', XDG_CACHE_HOME: '/home/user/.cache', XDG_CONFIG_HOME: '/home/user/.config' }

  assert.equal(runRustTests(['-p', 'pnpm-config'], { spawn, env }), 3)

  assert.equal(calls.length, 1)
  const [call] = calls
  assert.equal(call.command, 'cargo')
  assert.deepEqual(call.args, ['nextest', 'run', '-p', 'pnpm-config'])
  assert.notEqual(call.env.XDG_CACHE_HOME, env.XDG_CACHE_HOME)
  assert.notEqual(call.env.XDG_CONFIG_HOME, env.XDG_CONFIG_HOME)
  assert.ok(call.cacheDirExisted, 'the cache directory exists while the tests run')
  assert.ok(call.configDirExisted, 'the config directory exists while the tests run')
  assert.ok(!fs.existsSync(call.env.XDG_CACHE_HOME), 'the cache directory is removed after the run')
  assert.ok(!fs.existsSync(call.env.XDG_CONFIG_HOME), 'the config directory is removed after the run')
})

test('drops the proxy variables pnpm reads from the environment', () => {
  const { calls, spawn } = recordingSpawn()
  const env = { HOME: '/home/user', HTTPS_PROXY: 'http://proxy.test', http_proxy: 'http://proxy.test', NO_PROXY: 'localhost', PROXY: 'http://proxy.test' }

  runRustTests([], { spawn, env })

  const [{ env: passed }] = calls
  assert.deepEqual(['HTTPS_PROXY', 'http_proxy', 'NO_PROXY', 'PROXY'].filter((name) => name in passed), [])
  assert.equal(passed.HOME, '/home/user')
})

test('passes the proxy cargo would use as CARGO_HTTP_PROXY', () => {
  const { calls, spawn } = recordingSpawn()
  runRustTests([], { spawn, env: { https_proxy: 'http://https.test', http_proxy: 'http://http.test' } })
  runRustTests([], { spawn, env: { http_proxy: 'http://http.test' } })
  runRustTests([], { spawn, env: { CARGO_HTTP_PROXY: 'http://cargo.test', HTTPS_PROXY: 'http://https.test' } })
  runRustTests([], { spawn, env: {} })

  assert.deepEqual(calls.map((call) => call.env.CARGO_HTTP_PROXY), [
    'http://https.test',
    'http://http.test',
    'http://cargo.test',
    undefined,
  ])
})

test('drops npm and pnpm configuration from the environment', () => {
  const { calls, spawn } = recordingSpawn()
  const env = { HOME: '/home/user', npm_config_registry: 'https://example.test', PNPM_CONFIG_STORE_DIR: '/store' }

  runRustTests([], { spawn, env })

  const [{ env: passed }] = calls
  assert.equal(passed.npm_config_registry, undefined)
  assert.equal(passed.PNPM_CONFIG_STORE_DIR, undefined)
  assert.equal(passed.PNPM_CONFIG_CI, 'false')
  assert.equal(passed.PNPM_CONFIG_UPDATE_NOTIFIER, 'false')
  assert.equal(passed.HOME, '/home/user')
})

test('puts the tools of .config/tools first on PATH', () => {
  const { calls, spawn } = recordingSpawn()
  runRustTests([], { spawn, env: { Path: '/bin' } })

  const [call] = calls
  assert.equal(call.env.PATH, undefined)
  const [first, ...rest] = call.env.Path.split(path.delimiter)
  assert.equal(first, path.resolve(import.meta.dirname, '../../.config/tools/node_modules/.bin'))
  assert.deepEqual(rest, ['/bin'])
})
