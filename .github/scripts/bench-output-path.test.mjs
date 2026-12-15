import assert from 'node:assert/strict'
import { mkdirSync, mkdtempSync, realpathSync, rmSync, symlinkSync } from 'node:fs'
import { tmpdir } from 'node:os'
import path from 'node:path'
import { test } from 'node:test'
import { resolveBenchOutputPath } from './bench-output-path.mjs'

function inTempCwd (fn) {
  const cwd = process.cwd()
  const dir = realpathSync(mkdtempSync(path.join(tmpdir(), 'bench-output-path-')))
  process.chdir(dir)
  try {
    return fn(dir)
  } finally {
    process.chdir(cwd)
    rmSync(dir, { recursive: true, force: true })
  }
}

test('accepts a new file under .bench', () => {
  inTempCwd((dir) => {
    assert.equal(resolveBenchOutputPath('.bench/result.json'), path.join(dir, '.bench/result.json'))
  })
})

test('rejects a path outside .bench', () => {
  inTempCwd(() => {
    assert.throws(() => resolveBenchOutputPath('result.json'), /must be under \.bench/)
  })
})

test('rejects a dangling symlink as the output file', () => {
  inTempCwd((dir) => {
    mkdirSync('.bench')
    symlinkSync(path.join(dir, 'outside.json'), '.bench/result.json')
    assert.throws(() => resolveBenchOutputPath('.bench/result.json'), /must be under \.bench/)
  })
})

test('rejects a dangling symlink as an ancestor directory', () => {
  inTempCwd((dir) => {
    mkdirSync('.bench')
    symlinkSync(path.join(dir, 'outside'), '.bench/sub')
    assert.throws(() => resolveBenchOutputPath('.bench/sub/result.json'), /must be under \.bench/)
  })
})

test('rejects a dangling symlink as .bench', () => {
  inTempCwd((dir) => {
    symlinkSync(path.join(dir, 'outside'), '.bench')
    assert.throws(() => resolveBenchOutputPath('.bench/result.json'), /must be under \.bench/)
  })
})
