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
const capability = path.join(template, 'capability')
fs.mkdirSync(path.join(template, 'a', 'b'), { recursive: true })
fs.mkdirSync(capability)
fs.mkdirSync(path.join(outside, 'b'), { recursive: true })
fs.chmodSync(capability, 0o300)
fs.chmodSync(path.join(template, 'a', 'b'), 0o300)
fs.chmodSync(path.join(outside, 'b'), 0o700)

const memory = new globalThis.WebAssembly.Memory({ initial: 1, maximum: 2, shared: true })
const { wasi, imports } = createWasiFilesystem({ version: 'preview1', preopens: { '/': '/' } }, memory)
wasi.initialize({ exports: { memory } })
const pathBytes = new TextEncoder().encode(path.join(template, 'a', 'b'))
const templateBytes = new TextEncoder().encode(template)
new Uint8Array(memory.buffer, 64, pathBytes.length).set(pathBytes)
new Uint8Array(memory.buffer, 1024, templateBytes.length).set(templateBytes)

const capabilityBytes = new TextEncoder().encode(capability)
new Uint8Array(memory.buffer, 2048, capabilityBytes.length).set(capabilityBytes)
assert.equal(imports.grant_directory_mode_beneath(2048, capabilityBytes.length, 1024, templateBytes.length, 0o2070), 0)
assert.equal(fs.statSync(capability).mode & 0o7777, 0o2370)
fs.chmodSync(capability, 0o300)

const originalChmod = fs.fchmodSync
let swapped = false
let grantedMode
fs.fchmodSync = (descriptor, mode) => {
  const result = originalChmod(descriptor, mode)
  grantedMode = fs.fstatSync(descriptor).mode & 0o7777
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
assert.ok(grantedMode === 0o2370 || grantedMode === 0o300)
assert.ok(result === errno.ELOOP || result === errno.ENOTSUP)
assert.equal(fs.statSync(path.join(outside, 'b')).mode & 0o7777, 0o700)
assert.equal(fs.statSync(path.join(template, 'a.real', 'b')).mode & 0o7777, 0o300)
process.stdout.write('WebContainer permission grant stayed bound to the opened directory\n')
