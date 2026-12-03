import assert from 'node:assert/strict'
import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import { afterEach, beforeEach, describe, test } from 'node:test'

import { findVale } from './lint-prose.mjs'

describe('findVale', () => {
  let toolsDir
  beforeEach(() => {
    toolsDir = fs.mkdtempSync(path.join(os.tmpdir(), 'lint-prose-tools-'))
  })
  afterEach(() => {
    fs.rmSync(toolsDir, { recursive: true, force: true })
  })

  function installVale (bin) {
    const packageDir = path.join(toolsDir, 'node_modules/vale')
    fs.mkdirSync(packageDir, { recursive: true })
    fs.writeFileSync(path.join(packageDir, 'package.json'), JSON.stringify({ name: 'vale', bin: { vale: bin } }))
    return packageDir
  }

  test('returns the installed executable named by the package bin', () => {
    const packageDir = installVale('vale.exe')
    assert.equal(findVale(toolsDir), path.join(packageDir, 'vale.exe'))
  })

  test('falls back to vale on PATH when the tools are not installed', () => {
    assert.equal(findVale(toolsDir), 'vale')
  })

  test('throws when the installed manifest cannot be read', () => {
    const packageDir = path.join(toolsDir, 'node_modules/vale')
    fs.mkdirSync(packageDir, { recursive: true })
    fs.writeFileSync(path.join(packageDir, 'package.json'), '{')
    assert.throws(() => findVale(toolsDir), SyntaxError)
  })
})
