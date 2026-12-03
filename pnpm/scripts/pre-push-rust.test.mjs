import assert from 'node:assert/strict'
import { spawnSync } from 'node:child_process'
import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import process from 'node:process'
import { test } from 'node:test'
import { fileURLToPath } from 'node:url'
import { temporaryRepo } from './git-fixture.mjs'

const SCRIPT = path.join(path.dirname(fileURLToPath(import.meta.url)), 'pre-push-rust.sh')

function stubbedCheckout (context, { rustup = true, cargoDylint = true } = {}) {
  const dir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), 'pnpm-pre-push-')))
  context.after(() => fs.rmSync(dir, { recursive: true, force: true }))
  const bin = path.join(dir, 'bin')
  fs.mkdirSync(bin)
  const record = path.join(dir, 'dylint-env')
  const direct = path.join(dir, 'dylint-direct')
  const stub = (name, body) => fs.writeFileSync(path.join(bin, name), `#!/bin/sh\n${body}\nexit 0\n`, { mode: 0o755 })
  stub('cargo', `if [ "$1" = dylint ]; then env | grep '^GIT_' > '${record}'; fi`)
  if (cargoDylint) stub('cargo-dylint', `echo "$*" > '${direct}'`)
  if (rustup) stub('rustup', '')
  stub('typos', '')
  stub('taplo', '')
  // Not Node.js's own directory on PATH: it may hold the tools a test leaves out.
  fs.symlinkSync(process.execPath, path.join(bin, 'node'))
  fs.mkdirSync(path.join(dir, 'pnpm/scripts'), { recursive: true })
  fs.writeFileSync(path.join(dir, 'pnpm/scripts/rustfmt.mjs'), '')
  fs.copyFileSync(path.join(path.dirname(SCRIPT), 'cargo-dylint.mjs'), path.join(dir, 'pnpm/scripts/cargo-dylint.mjs'))
  return { dir, bin, record, direct }
}

test('runs cargo dylint without the git variables a hook inherits', { skip: process.platform === 'win32' }, (context) => {
  const repo = temporaryRepo(context, 'pnpm-pre-push-repo-')
  const { dir, bin, record } = stubbedCheckout(context)

  const result = spawnSync('bash', [SCRIPT], {
    cwd: dir,
    encoding: 'utf8',
    env: {
      PATH: [bin, '/usr/bin', '/bin'].join(path.delimiter),
      GIT_DIR: path.join(repo, '.git'),
      GIT_INDEX_FILE: path.join(repo, '.git/index'),
      GIT_WORK_TREE: repo,
    },
  })

  assert.equal(result.status, 0, result.stderr)
  assert.equal(fs.readFileSync(record, 'utf8'), '')
})

test('runs cargo-dylint directly when rustup is not on PATH', { skip: process.platform === 'win32' }, (context) => {
  const { dir, bin, record, direct } = stubbedCheckout(context, { rustup: false })

  const result = spawnSync('bash', [SCRIPT], {
    cwd: dir,
    encoding: 'utf8',
    env: { PATH: [bin, '/usr/bin', '/bin'].join(path.delimiter) },
  })

  assert.equal(result.status, 0, result.stderr)
  assert.equal(fs.readFileSync(direct, 'utf8').trim(), 'dylint --all -- --all-targets --workspace')
  assert.equal(fs.existsSync(record), false)
})

test('fails when cargo-dylint is not on PATH', { skip: process.platform === 'win32' }, (context) => {
  const { dir, bin, record } = stubbedCheckout(context, { cargoDylint: false })

  const result = spawnSync('bash', [SCRIPT], {
    cwd: dir,
    encoding: 'utf8',
    env: { PATH: [bin, '/usr/bin', '/bin'].join(path.delimiter) },
  })

  assert.equal(result.status, 1, result.stderr)
  assert.match(result.stderr, /cargo-dylint not found on PATH/)
  assert.equal(fs.existsSync(record), false)
})
