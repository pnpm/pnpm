import assert from 'node:assert/strict'
import fs from 'node:fs'
import path from 'node:path'
import process from 'node:process'
import { TextEncoder } from 'node:util'

import { createWasiFilesystem } from './runtime/host/filesystem.mjs'
import { errno } from './runtime/host/wasi-errno.mjs'

assert.ok('webcontainer' in process.versions)
const root = path.join(process.cwd(), 'permission-grant')
const template = path.join(root, 'template')
const outside = path.join(root, 'outside')
fs.mkdirSync(path.join(template, 'a', 'b'), { recursive: true })
fs.mkdirSync(path.join(outside, 'b'), { recursive: true })
fs.chmodSync(path.join(template, 'a', 'b'), 0o300)
fs.chmodSync(path.join(outside, 'b'), 0o700)

const memory = new globalThis.WebAssembly.Memory({ initial: 1, maximum: 2, shared: true })
const { wasi, imports } = createWasiFilesystem({ version: 'preview1', preopens: { '/': '/' } }, memory)
wasi.initialize({ exports: { memory } })
const pathBytes = new TextEncoder().encode(path.join(template, 'a', 'b'))
const templateBytes = new TextEncoder().encode(template)
new Uint8Array(memory.buffer, 64, pathBytes.length).set(pathBytes)
new Uint8Array(memory.buffer, 1024, templateBytes.length).set(templateBytes)

const originalChmod = fs.fchmodSync
let swapped = false
fs.fchmodSync = (descriptor, mode) => {
  const result = originalChmod(descriptor, mode)
  if (!swapped) {
    swapped = true
    fs.renameSync(path.join(template, 'a'), path.join(template, 'a.real'))
    fs.symlinkSync(outside, path.join(template, 'a'))
  }
  return result
}
let result
try {
  result = imports.grant_directory_mode_beneath(64, pathBytes.length, 1024, templateBytes.length, 0o2070)
} finally {
  fs.fchmodSync = originalChmod
}

assert.ok(swapped)
assert.equal(result, errno.ELOOP)
assert.equal(fs.statSync(path.join(outside, 'b')).mode & 0o7777, 0o700)
assert.equal(fs.statSync(path.join(template, 'a.real', 'b')).mode & 0o7777, 0o300)
process.stdout.write('WebContainer permission grant stayed bound to the opened directory\n')
