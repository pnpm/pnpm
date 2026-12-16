import assert from 'node:assert/strict'
import fs from 'node:fs'
import { spawnSync } from 'node:child_process'
import os from 'node:os'
import path from 'node:path'
import process from 'node:process'
import { test } from 'node:test'
import { TextDecoder, TextEncoder } from 'node:util'
import { setTimeout } from 'node:timers/promises'

import { createWasiFilesystem } from './filesystem.mjs'
import { errno } from './wasi-errno.mjs'

const { WebAssembly } = globalThis

function fixture (context) {
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), 'pnpm-wasm-fs-'))
  context.after(() => fs.rmSync(directory, { recursive: true, force: true }))
  const memory = new WebAssembly.Memory({ initial: 1, maximum: 2, shared: true })
  const { wasi, imports, acquireDescriptor } = createWasiFilesystem({ version: 'preview1', preopens: { '/': '/' } }, memory)
  wasi.initialize({ exports: { memory } })
  context.after(() => wasi.wasiImport.fd_close(3))
  function guestPath (file) {
    const bytes = new TextEncoder().encode(file)
    new Uint8Array(memory.buffer, 64, bytes.length).set(bytes)
    return [64, bytes.length]
  }
  return { directory, memory, wasi: wasi.wasiImport, imports, guestPath, acquireDescriptor }
}

test('private creation returns a WASI descriptor with private host mode before the first write', context => {
  const { directory, memory, wasi, imports, guestPath } = fixture(context)
  const file = path.join(directory, 'credential')
  assert.equal(imports.create_new(...guestPath(file), 0o600, 16), 0)
  const descriptor = new DataView(memory.buffer).getUint32(16, true)
  assert.equal(fs.statSync(file).mode & 0o777, 0o600)
  new Uint8Array(memory.buffer, 1024, 6).set(new TextEncoder().encode('secret'))
  const view = new DataView(memory.buffer)
  view.setUint32(32, 1024, true)
  view.setUint32(36, 6, true)
  assert.equal(wasi.fd_write(descriptor, 32, 1, 40), 0)
  assert.equal(fs.readFileSync(file, 'utf8'), 'secret')
  assert.equal(wasi.fd_close(descriptor), 0)
  assert.equal(imports.fchmod(descriptor, 0o777), 8)
})

test('exclusive creation rejects a symlink without changing its target', context => {
  const { directory, wasi, imports, guestPath } = fixture(context)
  const target = path.join(directory, 'target')
  const link = path.join(directory, 'link')
  fs.writeFileSync(target, 'keep', { mode: 0o600 })
  fs.symlinkSync(target, link)
  assert.equal(imports.create_new(...guestPath(link), 0o644, 16), 20)
  assert.equal(fs.readFileSync(target, 'utf8'), 'keep')
  assert.equal(fs.statSync(target).mode & 0o777, 0o600)
  assert.equal(imports.open_nofollow(...guestPath(link), 16), 32)
  assert.equal(wasi.fd_close(99), 8)
})

test('chmod stays bound to the opened file after its path is replaced', context => {
  const { directory, memory, wasi, imports, guestPath } = fixture(context)
  const file = path.join(directory, 'original')
  const moved = path.join(directory, 'moved')
  assert.equal(imports.create_new(...guestPath(file), 0o600, 16), 0)
  const descriptor = new DataView(memory.buffer).getUint32(16, true)
  fs.renameSync(file, moved)
  fs.writeFileSync(file, 'replacement', { mode: 0o600 })
  assert.equal(imports.fchmod(descriptor, 0o755), 0)
  assert.equal(fs.statSync(moved).mode & 0o777, 0o755)
  assert.equal(fs.statSync(file).mode & 0o777, 0o600)
  assert.equal(imports.fmode(descriptor, 20), 0)
  assert.equal(new DataView(memory.buffer).getUint32(20, true) & 0o777, 0o755)
  assert.equal(wasi.fd_close(descriptor), 0)
})

test('directory grant rejects an intermediate symlink below its template', context => {
  const { directory, memory, imports, guestPath } = fixture(context)
  const template = path.join(directory, 'store')
  const outside = path.join(directory, 'outside')
  fs.mkdirSync(template)
  fs.mkdirSync(path.join(outside, 'child'), { recursive: true })
  fs.chmodSync(path.join(outside, 'child'), 0o700)
  fs.symlinkSync(outside, path.join(template, 'link'))
  const target = path.join(template, 'link', 'child')
  const templateBytes = new TextEncoder().encode(template)
  new Uint8Array(memory.buffer, 1024, templateBytes.length).set(templateBytes)
  const refused = imports.grant_directory_mode_beneath(...guestPath(target), 1024, templateBytes.length, 0o2070)
  assert.ok(refused === errno.ELOOP || refused === errno.ENOTDIR, `grant refused with ${refused}`)
  assert.equal(fs.statSync(path.join(outside, 'child')).mode & 0o777, 0o700)
  fs.mkdirSync(path.join(template, 'real'))
  assert.equal(imports.grant_directory_mode_beneath(...guestPath(path.join(template, 'real')), 1024, templateBytes.length, 0o2070), 0)
})

test('Linux directory grant stays bound to the opened template after a rename', { skip: process.platform !== 'linux' || 'webcontainer' in process.versions }, context => {
  const { directory, memory, imports, guestPath } = fixture(context)
  const template = path.join(directory, 'template')
  const moved = path.join(directory, 'moved')
  const outside = path.join(directory, 'outside')
  fs.mkdirSync(path.join(template, 'child'), { recursive: true })
  fs.mkdirSync(path.join(outside, 'child'), { recursive: true })
  fs.chmodSync(path.join(template, 'child'), 0o300)
  fs.chmodSync(path.join(outside, 'child'), 0o300)
  const templateBytes = new TextEncoder().encode(template)
  new Uint8Array(memory.buffer, 1024, templateBytes.length).set(templateBytes)
  const originalOpen = fs.openSync
  let movedTemplate = false
  fs.openSync = (file, ...args) => {
    const descriptor = originalOpen(file, ...args)
    if (file === template && !movedTemplate) {
      movedTemplate = true
      fs.renameSync(template, moved)
      fs.symlinkSync(outside, template)
    }
    return descriptor
  }
  try {
    assert.equal(imports.grant_directory_mode_beneath(...guestPath(path.join(template, 'child')), 1024, templateBytes.length, 0o2070), 0)
  } finally {
    fs.openSync = originalOpen
  }
  assert.equal(fs.statSync(path.join(moved, 'child')).mode & 0o7777, 0o2370)
  assert.equal(fs.statSync(path.join(outside, 'child')).mode & 0o7777, 0o300)
  fs.chmodSync(path.join(moved, 'child'), 0o700)
  fs.chmodSync(path.join(outside, 'child'), 0o700)
})

test('the portable directory grant applies inherited bits without procfd support', context => {
  const { directory, memory, imports, guestPath } = fixture(context)
  const template = path.join(directory, 'template')
  const child = path.join(template, 'child')
  fs.mkdirSync(child, { recursive: true })
  fs.chmodSync(child, 0o700)
  const templateBytes = new TextEncoder().encode(template)
  new Uint8Array(memory.buffer, 1024, templateBytes.length).set(templateBytes)
  const originalExists = fs.existsSync
  fs.existsSync = file => file === '/proc/self/fd' ? false : originalExists(file)
  try {
    assert.equal(imports.grant_directory_mode_beneath(...guestPath(child), 1024, templateBytes.length, 0o2070), 0)
  } finally {
    fs.existsSync = originalExists
  }
  assert.equal(fs.statSync(child).mode & 0o7777, 0o2770)
  fs.chmodSync(child, 0o755)
})

function swapMidWalkFixture (context) {
  const { directory, memory, imports, guestPath } = fixture(context)
  const template = path.join(directory, 'template')
  const outside = path.join(directory, 'outside')
  fs.mkdirSync(path.join(template, 'a', 'b'), { recursive: true })
  fs.mkdirSync(path.join(outside, 'b'), { recursive: true })
  fs.chmodSync(path.join(template, 'a', 'b'), 0o700)
  fs.chmodSync(path.join(outside, 'b'), 0o755)
  const target = path.join(template, 'a', 'b')
  const templateBytes = new TextEncoder().encode(template)
  new Uint8Array(memory.buffer, 1024, templateBytes.length).set(templateBytes)
  const originalExists = fs.existsSync
  fs.existsSync = file => file === '/proc/self/fd' ? false : originalExists(file)
  return { imports, guestPath, target, template, outside, templateBytes, originalExists }
}

test('the portable directory grant fails closed when a walked directory is swapped mid-walk', context => {
  const { imports, guestPath, target, template, outside, templateBytes, originalExists } = swapMidWalkFixture(context)
  const originalLstat = fs.lstatSync
  let swapped = false
  fs.lstatSync = (file, ...args) => {
    if (!swapped && file === target) {
      swapped = true
      fs.renameSync(path.join(template, 'a'), path.join(template, 'a.real'))
      fs.symlinkSync(outside, path.join(template, 'a'))
    }
    return originalLstat(file, ...args)
  }
  try {
    assert.equal(imports.grant_directory_mode_beneath(...guestPath(target), 1024, templateBytes.length, 0o2070), errno.ELOOP)
  } finally {
    fs.lstatSync = originalLstat
    fs.existsSync = originalExists
  }
  assert.equal(fs.statSync(path.join(outside, 'b')).mode & 0o7777, 0o755)
  assert.equal(fs.statSync(path.join(template, 'a.real', 'b')).mode & 0o7777, 0o700)
  fs.chmodSync(path.join(template, 'a.real', 'b'), 0o755)
  fs.chmodSync(path.join(outside, 'b'), 0o755)
})

test('the portable directory grant refuses a replacement before opening its handle', context => {
  const { imports, guestPath, target, template, outside, templateBytes, originalExists } = swapMidWalkFixture(context)
  const originalOpen = fs.openSync
  const originalChmod = fs.chmodSync
  let swapped = false
  fs.openSync = (file, ...args) => {
    if (!swapped && file === target) {
      swapped = true
      fs.renameSync(path.join(template, 'a'), path.join(template, 'a.real'))
      fs.symlinkSync(outside, path.join(template, 'a'))
    }
    return originalOpen(file, ...args)
  }
  fs.chmodSync = (file, ...args) => {
    if (!swapped && file === target) {
      swapped = true
      fs.renameSync(path.join(template, 'a'), path.join(template, 'a.real'))
      fs.symlinkSync(outside, path.join(template, 'a'))
    }
    return originalChmod(file, ...args)
  }
  try {
    assert.equal(imports.grant_directory_mode_beneath(...guestPath(target), 1024, templateBytes.length, 0o2070), errno.ELOOP)
  } finally {
    fs.openSync = originalOpen
    fs.chmodSync = originalChmod
    fs.existsSync = originalExists
  }
  assert.ok(swapped)
  assert.equal(fs.statSync(path.join(outside, 'b')).mode & 0o7777, 0o755)
  assert.equal(fs.statSync(path.join(template, 'a.real', 'b')).mode & 0o7777, 0o700)
  fs.chmodSync(path.join(template, 'a.real', 'b'), 0o755)
  fs.chmodSync(path.join(outside, 'b'), 0o755)
})

test('the portable directory grant restores the opened mode when the target moves during chmod', context => {
  const { imports, guestPath, target, template, outside, templateBytes, originalExists } = swapMidWalkFixture(context)
  const originalFchmod = fs.fchmodSync
  let swapped = false
  fs.fchmodSync = (descriptor, ...args) => {
    const result = originalFchmod(descriptor, ...args)
    if (!swapped) {
      swapped = true
      fs.renameSync(path.join(template, 'a'), path.join(template, 'a.real'))
    }
    return result
  }
  try {
    assert.equal(imports.grant_directory_mode_beneath(...guestPath(target), 1024, templateBytes.length, 0o2070), errno.ELOOP)
  } finally {
    fs.fchmodSync = originalFchmod
    fs.existsSync = originalExists
  }
  assert.ok(swapped)
  assert.equal(fs.statSync(path.join(template, 'a.real', 'b')).mode & 0o7777, 0o700)
  assert.equal(fs.statSync(path.join(outside, 'b')).mode & 0o7777, 0o755)
  fs.chmodSync(path.join(template, 'a.real', 'b'), 0o755)
  fs.chmodSync(path.join(outside, 'b'), 0o755)
})

test('the portable directory grant reports unsupported when a descriptor chmod is ineffective', context => {
  const { imports, guestPath, target, templateBytes, originalExists } = swapMidWalkFixture(context)
  const originalFchmod = fs.fchmodSync
  fs.fchmodSync = () => {}
  try {
    assert.equal(imports.grant_directory_mode_beneath(...guestPath(target), 1024, templateBytes.length, 0o2070), errno.ENOTSUP)
  } finally {
    fs.fchmodSync = originalFchmod
    fs.existsSync = originalExists
  }
  assert.equal(fs.statSync(target).mode & 0o7777, 0o700)
})

test('the portable directory grant reports unsupported when the host cannot open an owned directory', context => {
  const { imports, guestPath, target, templateBytes, originalExists } = swapMidWalkFixture(context)
  const originalOpen = fs.openSync
  fs.openSync = (file, ...args) => {
    if (file === target) throw Object.assign(new Error('permission denied'), { code: 'EACCES' })
    return originalOpen(file, ...args)
  }
  try {
    assert.equal(imports.grant_directory_mode_beneath(...guestPath(target), 1024, templateBytes.length, 0o2070), errno.ENOTSUP)
  } finally {
    fs.openSync = originalOpen
    fs.existsSync = originalExists
  }
  assert.equal(fs.statSync(target).mode & 0o7777, 0o700)
})

for (const [description, mode] of [['unreadable', 0o300], ['unsearchable', 0o600]]) {
  test(`the portable directory grant applies inherited bits to ${description} directories on macOS`, { skip: process.platform !== 'darwin' }, context => {
    const { directory, memory, imports, guestPath } = fixture(context)
    const template = path.join(directory, 'template')
    const target = path.join(template, 'child')
    fs.mkdirSync(target, { recursive: true })
    fs.chmodSync(target, mode)
    const templateBytes = new TextEncoder().encode(template)
    new Uint8Array(memory.buffer, 1024, templateBytes.length).set(templateBytes)
    const originalExists = fs.existsSync
    let result
    let grantedMode
    fs.existsSync = file => file === '/proc/self/fd' ? false : originalExists(file)
    try {
      result = imports.grant_directory_mode_beneath(...guestPath(target), 1024, templateBytes.length, 0o2070)
      grantedMode = fs.statSync(target).mode & 0o7777
    } finally {
      fs.existsSync = originalExists
      fs.chmodSync(target, 0o700)
    }
    assert.equal(result, 0)
    assert.equal(grantedMode, mode | 0o2070)
  })
}

test('the portable directory grant restores mode when checking the changed mode fails', context => {
  const { imports, guestPath, target, template, outside, templateBytes, originalExists } = swapMidWalkFixture(context)
  const originalFstat = fs.fstatSync
  const originalFchmod = fs.fchmodSync
  let descriptorStats = 0
  fs.fstatSync = (descriptor, ...args) => {
    if (++descriptorStats === 2) throw Object.assign(new Error('stat failed'), { code: 'EIO' })
    return originalFstat(descriptor, ...args)
  }
  fs.fchmodSync = (descriptor, ...args) => {
    const result = originalFchmod(descriptor, ...args)
    if (descriptorStats === 1) fs.renameSync(path.join(template, 'a'), path.join(template, 'a.real'))
    return result
  }
  try {
    assert.equal(imports.grant_directory_mode_beneath(...guestPath(target), 1024, templateBytes.length, 0o2070), errno.EIO)
  } finally {
    fs.fstatSync = originalFstat
    fs.fchmodSync = originalFchmod
    fs.existsSync = originalExists
  }
  assert.equal(fs.statSync(path.join(template, 'a.real', 'b')).mode & 0o7777, 0o700)
  assert.equal(fs.statSync(path.join(outside, 'b')).mode & 0o7777, 0o755)
})

test('the portable directory grant fails closed on a replaced ancestor when no mode change is needed', context => {
  const { imports, guestPath, target, template, templateBytes, originalExists } = swapMidWalkFixture(context)
  fs.chmodSync(target, 0o2370)
  const originalLstat = fs.lstatSync
  let targetReads = 0
  fs.lstatSync = (file, ...args) => {
    if (file === target && ++targetReads === 2) {
      fs.renameSync(path.join(template, 'a'), path.join(template, 'a.real'))
      fs.symlinkSync(path.join(template, 'a.real'), path.join(template, 'a'))
    }
    return originalLstat(file, ...args)
  }
  try {
    assert.equal(imports.grant_directory_mode_beneath(...guestPath(target), 1024, templateBytes.length, 0o2070), errno.ELOOP)
  } finally {
    fs.lstatSync = originalLstat
    fs.existsSync = originalExists
  }
  assert.equal(fs.statSync(path.join(template, 'a.real', 'b')).mode & 0o7777, 0o2370)
  fs.chmodSync(path.join(template, 'a.real', 'b'), 0o755)
})

test('the portable directory grant applies the bits on a host without an owner check', context => {
  const { imports, guestPath, target, templateBytes, originalExists } = swapMidWalkFixture(context)
  const ownedGetuid = process.getuid
  delete process.getuid
  try {
    assert.equal(imports.grant_directory_mode_beneath(...guestPath(target), 1024, templateBytes.length, 0o2070), 0)
  } finally {
    process.getuid = ownedGetuid
    fs.existsSync = originalExists
  }
  assert.equal(fs.statSync(target).mode & 0o7777, 0o2770)
  fs.chmodSync(target, 0o755)
})

test('ordinary WASI opens join the same descriptor mapping and follow relative symlinks', context => {
  const { directory, memory, wasi, imports, guestPath } = fixture(context)
  const target = path.join(directory, 'target')
  fs.writeFileSync(target, 'data', { mode: 0o600 })
  const link = path.join(directory, 'link')
  fs.symlinkSync('target', link)
  assert.equal(wasi.path_open(3, 1, ...guestPath(link), 0, 2n | 2097152n, 0n, 0, 16), 0)
  const descriptor = new DataView(memory.buffer).getUint32(16, true)
  assert.equal(imports.fchmod(descriptor, 0o700), 0)
  assert.equal(fs.statSync(target).mode & 0o777, 0o700)
  assert.equal(wasi.fd_close(descriptor), 0)
})

test('descriptor renumbering moves permission operations to the destination', context => {
  const { directory, memory, wasi, imports, guestPath } = fixture(context)
  assert.equal(imports.create_new(...guestPath(path.join(directory, 'source')), 0o600, 16), 0)
  const source = new DataView(memory.buffer).getUint32(16, true)
  assert.equal(imports.create_new(...guestPath(path.join(directory, 'destination')), 0o600, 16), 0)
  const destination = new DataView(memory.buffer).getUint32(16, true)
  assert.equal(wasi.fd_renumber(source, destination), 0)
  assert.equal(imports.fchmod(source, 0o700), 8)
  assert.equal(imports.fchmod(destination, 0o700), 0)
  assert.equal(fs.statSync(path.join(directory, 'source')).mode & 0o777, 0o700)
  assert.equal(fs.statSync(path.join(directory, 'destination')).mode & 0o777, 0o600)
  assert.equal(wasi.fd_close(destination), 0)
})

test('filesystem extensions reject a remapped root', context => {
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), 'pnpm-wasm-confined-'))
  context.after(() => fs.rmSync(directory, { recursive: true, force: true }))
  const memory = new WebAssembly.Memory({ initial: 1 })
  const { wasi, imports, close } = createWasiFilesystem({ version: 'preview1', preopens: { '/': directory } }, memory)
  wasi.initialize({ exports: { memory } })
  context.after(close)
  const bytes = new TextEncoder().encode('/../../outside')
  new Uint8Array(memory.buffer, 64, bytes.length).set(bytes)
  assert.equal(imports.create_new(64, bytes.length, 0o600, 16), 2)
  assert.equal(imports.open_nofollow(64, bytes.length, 16), 2)
  assert.equal(imports.lmode(64, bytes.length, 16), 2)
})

test('secure lock directory rejects a substituted symlink', context => {
  const { directory, imports, guestPath } = fixture(context)
  const target = path.join(directory, 'target')
  const lock = path.join(directory, 'lock')
  fs.mkdirSync(target, { mode: 0o755 })
  fs.symlinkSync(target, lock)
  assert.equal(imports.secure_directory(...guestPath(lock)), 54)
  assert.equal(fs.statSync(target).mode & 0o777, 0o755)
  fs.unlinkSync(lock)
  assert.equal(imports.secure_directory(...guestPath(lock)), 0)
  assert.equal(fs.statSync(lock).mode & 0o777, 0o700)
})

test('WASI creates an absolute symlink under the full host root preopen', context => {
  const { directory, memory, wasi } = fixture(context)
  const target = path.join(directory, 'missing-target')
  const link = path.join(directory, 'absolute-link')
  const targetBytes = new TextEncoder().encode(target)
  const linkBytes = new TextEncoder().encode(link)
  new Uint8Array(memory.buffer, 64, targetBytes.length).set(targetBytes)
  new Uint8Array(memory.buffer, 1024, linkBytes.length).set(linkBytes)
  assert.equal(wasi.path_symlink(64, targetBytes.length, 3, 1024, linkBytes.length), 0)
  assert.equal(fs.readlinkSync(link), target)
})


test('opening a missing lock file leaves its creation to create_new', context => {
  const { directory, imports, guestPath } = fixture(context)
  const file = path.join(directory, 'missing.lock')
  assert.equal(imports.open_lock(...guestPath(file), 16), 44)
  assert.equal(fs.existsSync(file), false)
})

test('closing a WASI descriptor releases its file lease', async context => {
  const { directory, memory, wasi, imports, guestPath } = fixture(context)
  const file = path.join(directory, 'lease')
  assert.equal(imports.create_new(...guestPath(file), 0o600, 16), 0)
  const source = new DataView(memory.buffer).getUint32(16, true)
  assert.equal(imports.open_lock(...guestPath(file), 16), 0)
  const other = new DataView(memory.buffer).getUint32(16, true)
  const deadline = Date.now() + 5000
  while (imports.try_lock(source, 1) !== 0) {
    assert.ok(Date.now() < deadline)
    // eslint-disable-next-line no-await-in-loop -- Poll until the previous lock attempt completes.
    await setTimeout(5)
  }
  assert.equal(imports.try_lock(other, 1), 6)
  assert.equal(wasi.fd_close(source), 0)
  while (imports.try_lock(other, 1) !== 0) {
    assert.ok(Date.now() < deadline)
    // eslint-disable-next-line no-await-in-loop -- Poll until the previous lock attempt completes.
    await setTimeout(5)
  }
  assert.equal(wasi.fd_close(other), 0)
})


test('host descriptor leases survive guest close until every consumer releases', context => {
  const { directory, memory, wasi, imports, guestPath, acquireDescriptor } = fixture(context)
  const file = path.join(directory, 'leased')
  assert.equal(imports.create_new(...guestPath(file), 0o600, 16), 0)
  const descriptor = new DataView(memory.buffer).getUint32(16, true)
  const first = acquireDescriptor(descriptor)
  const second = acquireDescriptor(descriptor)
  assert.equal(wasi.fd_close(descriptor), 0)
  assert.throws(() => acquireDescriptor(descriptor), { code: 'EBADF' })
  first.release()
  first.release()
  fs.writeSync(second.fd, 'output after guest close')
  assert.equal(fs.readFileSync(file, 'utf8'), 'output after guest close')
  second.release()
  assert.throws(() => fs.fstatSync(second.fd), { code: 'EBADF' })
})


test('cross-user store ownership is rejected before recovery', { skip: process.getuid() === 0 }, context => {
  const { memory, wasi, imports, guestPath } = fixture(context)
  assert.equal(imports.open_nofollow(...guestPath('/etc/passwd'), 16), 0)
  const descriptor = new DataView(memory.buffer).getUint32(16, true)
  assert.equal(imports.check_owner(descriptor), 2)
  assert.equal(wasi.fd_close(descriptor), 0)
})

test('SQLite sidecars receive the private database mode at creation', context => {
  const { directory, memory, wasi, imports, guestPath } = fixture(context)
  const database = path.join(directory, 'index.db')
  fs.writeFileSync(database, 'private metadata', { mode: 0o600 })
  assert.equal(imports.sqlite_register(...guestPath(database), 1), 0)
  for (const suffix of ['-journal', '-wal', '-shm']) {
    const file = database + suffix
    assert.equal(wasi.path_open(3, 0, ...guestPath(file), 5, 64n | 2097152n, 0n, 0, 16), 0)
    assert.equal(fs.statSync(file).mode & 0o777, 0o600)
    assert.equal(wasi.fd_close(new DataView(memory.buffer).getUint32(16, true)), 0)
  }
  assert.equal(imports.sqlite_register(...guestPath(database), 0), 0)
})

test('random device reads never pass shared memory to host WebCrypto', context => {
  const { memory, wasi, guestPath } = fixture(context)
  assert.equal(wasi.path_open(3, 1, ...guestPath('/dev/urandom'), 0, 2n | 2097152n, 0n, 0, 16), 0)
  const view = new DataView(memory.buffer)
  const descriptor = view.getUint32(16, true)
  const read = fs.readSync
  context.mock.method(fs, 'readSync', (native, buffer, ...args) => {
    assert.equal(buffer.buffer instanceof globalThis.SharedArrayBuffer, false)
    return read(native, buffer, ...args)
  })
  view.setUint32(32, 1024, true)
  view.setUint32(36, 32, true)
  assert.equal(wasi.fd_read(descriptor, 32, 1, 40), 0)
  assert.equal(view.getUint32(40, true), 32)
  assert.ok(new Uint8Array(memory.buffer, 1024, 32).some(byte => byte !== 0))
  assert.equal(wasi.fd_close(descriptor), 0)
})

test('executable access follows the host file permission check', context => {
  const { directory, imports, guestPath } = fixture(context)
  const file = path.join(directory, 'command')
  fs.writeFileSync(file, 'command', { mode: 0o600 })
  assert.equal(imports.path_access_executable(...guestPath(file)), 2)
  context.mock.method(fs, 'accessSync', () => {})
  assert.equal(imports.path_access_executable(...guestPath(file)), 2)
  fs.chmodSync(file, 0o700)
  assert.equal(imports.path_access_executable(...guestPath(file)), 0)
  assert.equal(imports.path_access_executable(...guestPath(path.join(directory, 'missing'))), 44)
})

test('WASI resolves nested parent segments in absolute and preopen-relative paths', context => {
  const { directory, wasi, guestPath } = fixture(context)
  fs.mkdirSync(path.join(directory, 'packages', 'local'), { recursive: true })
  for (const absolute of [true, false]) {
    const name = absolute ? 'absolute-pack' : 'relative-pack'
    const destination = `${directory}/packages/local/../../${name}`
    assert.equal(wasi.path_create_directory(3, ...guestPath(absolute ? destination : destination.slice(1))), 0)
    assert.ok(fs.statSync(path.join(directory, name)).isDirectory())
    assert.equal(wasi.path_remove_directory(3, ...guestPath(`${directory}/packages/../${name}`)), 0)
    assert.equal(fs.existsSync(path.join(directory, name)), false)
  }
})

test('WASI preserves relative symlink targets with parent segments', context => {
  const { directory, memory, wasi, guestPath } = fixture(context)
  const nested = path.join(directory, 'packages', 'local')
  fs.mkdirSync(nested, { recursive: true })
  fs.writeFileSync(path.join(directory, 'source'), 'linked bytes')
  const target = '../../source'
  const targetBytes = new TextEncoder().encode(target)
  new Uint8Array(memory.buffer, 1024, targetBytes.length).set(targetBytes)
  const link = `${directory}/packages/local/../local/link`
  assert.equal(wasi.path_symlink(1024, targetBytes.length, 3, ...guestPath(link)), 0)
  assert.equal(fs.readlinkSync(path.join(nested, 'link')), target)
  assert.equal(fs.readFileSync(path.join(nested, 'link'), 'utf8'), 'linked bytes')
  assert.equal(wasi.path_open(3, 1, ...guestPath(link), 0, 2n | 2097152n, 0n, 0, 16), 0)
  assert.equal(wasi.fd_close(new DataView(memory.buffer).getUint32(16, true)), 0)
})

test('WASI fd_readdir snapshots entries across unlinks and tolerates broken symlinks', context => {
  const { directory, memory, wasi, guestPath } = fixture(context)
  const targetDir = path.join(directory, 'readdir-unlink')
  fs.mkdirSync(targetDir)
  for (let index = 0; index < 6; index++) fs.writeFileSync(path.join(targetDir, `file-${index}.txt`), 'x')
  fs.symlinkSync('missing-target', path.join(targetDir, 'dangling-link'))

  assert.equal(wasi.path_open(3, 1, ...guestPath(targetDir), 0, 1n << 14n, 1n << 14n, 0, 16), 0)
  const descriptor = new DataView(memory.buffer).getUint32(16, true)

  let cookie = 0n
  const seen = []
  while (true) {
    assert.equal(wasi.fd_readdir(descriptor, 1024, 96, cookie, 20), 0)
    const used = new DataView(memory.buffer).getUint32(20, true)
    if (used === 0) break
    let offset = 0
    let advanced = false
    while (offset + 24 <= used) {
      const view = new DataView(memory.buffer, 1024 + offset)
      const next = view.getBigUint64(0, true)
      const nameLength = view.getUint32(16, true)
      if (offset + 24 + nameLength > used) break
      const name = new TextDecoder().decode(Uint8Array.from(new Uint8Array(memory.buffer, 1024 + offset + 24, nameLength)))
      offset += 24 + nameLength
      cookie = next
      advanced = true
      seen.push(name)
      fs.unlinkSync(path.join(targetDir, name))
    }
    if (!advanced) break
  }

  assert.equal(seen.length, 7)
  assert.deepEqual(fs.readdirSync(targetDir), [])
  assert.equal(wasi.fd_close(descriptor), 0)
  assert.equal(wasi.path_remove_directory(3, ...guestPath(targetDir)), 0)
})

test('WASI fd_readdir validates descriptor state, capability rights, and directory type', context => {
  const { directory, memory, wasi, guestPath } = fixture(context)
  const file = path.join(directory, 'plain.txt')
  fs.writeFileSync(file, 'hello')

  assert.equal(wasi.path_open(3, 1, ...guestPath(directory), 0, 2n, 0n, 0, 16), 0)
  const deniedDescriptor = new DataView(memory.buffer).getUint32(16, true)
  assert.equal(wasi.fd_readdir(deniedDescriptor, 1024, 96, 0n, 20), errno.ENOTCAPABLE)
  assert.equal(wasi.fd_close(deniedDescriptor), 0)
  assert.equal(wasi.fd_readdir(deniedDescriptor, 1024, 96, 0n, 20), errno.EBADF)

  assert.equal(wasi.path_open(3, 1, ...guestPath(file), 0, 1n << 14n, 0n, 0, 16), 0)
  const fileDescriptor = new DataView(memory.buffer).getUint32(16, true)
  assert.equal(wasi.fd_readdir(fileDescriptor, 1024, 96, 0n, 20), errno.ENOTDIR)
  assert.equal(wasi.fd_close(fileDescriptor), 0)
})

test('WASI fd_readdir honors fd_fdstat_set_rights capability reduction', context => {
  const { directory, memory, wasi, guestPath } = fixture(context)
  const targetDir = path.join(directory, 'rights-drop')
  fs.mkdirSync(targetDir)
  fs.writeFileSync(path.join(targetDir, 'entry.txt'), 'ok')

  const fdReaddirRight = 1n << 14n
  assert.equal(wasi.path_open(3, 1, ...guestPath(targetDir), 0, fdReaddirRight, fdReaddirRight, 0, 16), 0)
  const descriptor = new DataView(memory.buffer).getUint32(16, true)

  assert.equal(wasi.fd_readdir(descriptor, 1024, 96, 0n, 20), 0)
  assert.ok(new DataView(memory.buffer).getUint32(20, true) > 0)

  assert.equal(wasi.fd_fdstat_set_rights(descriptor, 0n, 0n), 0)
  assert.equal(wasi.fd_readdir(descriptor, 1024, 96, 0n, 20), errno.ENOTCAPABLE)
  assert.equal(wasi.fd_close(descriptor), 0)
})

test('WASI fd_readdir handles guest memory offset zero and validates invalid descriptors at offset zero', context => {
  const { directory, memory, wasi, guestPath } = fixture(context)
  const targetDir = path.join(directory, 'offset-zero')
  fs.mkdirSync(targetDir)
  fs.writeFileSync(path.join(targetDir, 'a.txt'), 'ok')

  assert.equal(wasi.fd_readdir(9999, 0, 96, 0n, 0), errno.EBADF)

  assert.equal(wasi.path_open(3, 1, ...guestPath(targetDir), 0, 1n << 14n, 1n << 14n, 0, 16), 0)
  const descriptor = new DataView(memory.buffer).getUint32(16, true)

  assert.equal(wasi.fd_readdir(descriptor, 0, 96, 0n, 96), 0)
  const usedAtZeroBuf = new DataView(memory.buffer).getUint32(96, true)
  assert.equal(usedAtZeroBuf, 29)
  const name = new TextDecoder().decode(Uint8Array.from(new Uint8Array(memory.buffer, 24, 5)))
  assert.equal(name, 'a.txt')

  assert.equal(wasi.fd_readdir(descriptor, 1024, 96, 0n, 0), 0)
  assert.equal(new DataView(memory.buffer).getUint32(0, true), 29)
  assert.equal(wasi.fd_close(descriptor), 0)
})

test('standard streams that are not terminals are not reported as terminals', context => {
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), 'pnpm-wasm-stdio-'))
  context.after(() => fs.rmSync(directory, { recursive: true, force: true }))
  const errorFile = fs.openSync(path.join(directory, 'stderr'), 'w')
  context.after(() => fs.closeSync(errorFile))
  const script = `
    import { createWasiFilesystem } from ${JSON.stringify(import.meta.resolve('./filesystem.mjs'))}
    const memory = new WebAssembly.Memory({ initial: 1, maximum: 2, shared: true })
    const { wasi } = createWasiFilesystem({ version: 'preview1' }, memory)
    wasi.initialize({ exports: { memory } })
    const view = new DataView(memory.buffer)
    const streams = [0, 1, 2].map(descriptor => {
      const result = wasi.wasiImport.fd_fdstat_get(descriptor, 64)
      return { result, type: view.getUint8(64), seekAndTell: Number(view.getBigUint64(72, true) & 36n) }
    })
    process.stdout.write(JSON.stringify(streams))
  `
  const child = spawnSync(process.execPath, ['--input-type=module', '--eval', script], {
    stdio: ['ignore', 'pipe', errorFile],
    encoding: 'utf8',
  })
  assert.equal(child.status, 0, fs.readFileSync(path.join(directory, 'stderr'), 'utf8'))
  const [stdin, stdout, stderr] = JSON.parse(child.stdout)
  // /dev/null keeps its runtime rights, which lack seek and tell.
  assert.deepEqual(stdin, { result: 0, type: 0, seekAndTell: 0 })
  assert.equal(stdout.result, 0)
  assert.notEqual(stdout.type, 2)
  assert.deepEqual(stderr, { result: 0, type: 4, seekAndTell: 0 })
})

test('a descriptor renumbered onto a standard stream keeps its runtime file type', context => {
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), 'pnpm-wasm-stdio-'))
  context.after(() => fs.rmSync(directory, { recursive: true, force: true }))
  fs.writeFileSync(path.join(directory, 'file'), '')
  const script = `
    import { createWasiFilesystem } from ${JSON.stringify(import.meta.resolve('./filesystem.mjs'))}
    const memory = new WebAssembly.Memory({ initial: 1, maximum: 2, shared: true })
    const { wasi } = createWasiFilesystem({ version: 'preview1', preopens: { '/': '/' } }, memory)
    wasi.initialize({ exports: { memory } })
    const view = new DataView(memory.buffer)
    function open (file, flags) {
      const bytes = new TextEncoder().encode(file.slice(1))
      new Uint8Array(memory.buffer, 256, bytes.length).set(bytes)
      const result = wasi.wasiImport.path_open(3, 1, 256, bytes.length, flags, 0n, 0n, 0, 16)
      if (result !== 0) throw new Error('path_open failed: ' + result)
      return view.getUint32(16, true)
    }
    wasi.wasiImport.fd_renumber(open(${JSON.stringify(directory)}, 2), 0)
    open(${JSON.stringify(path.join(directory, 'file'))}, 0)
    wasi.wasiImport.fd_fdstat_get(0, 64)
    process.stdout.write(String(view.getUint8(64)))
  `
  const child = spawnSync(process.execPath, ['--input-type=module', '--eval', script], {
    stdio: ['ignore', 'pipe', 'pipe'],
    encoding: 'utf8',
  })
  assert.equal(child.status, 0, child.stderr)
  assert.equal(child.stdout, '3')
})

test('close releases guest files in standard slots and keeps inherited streams open', context => {
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), 'pnpm-wasm-stdio-'))
  context.after(() => fs.rmSync(directory, { recursive: true, force: true }))
  fs.writeFileSync(path.join(directory, 'file'), '')
  const script = `
    import fs from 'node:fs'
    import { createWasiFilesystem } from ${JSON.stringify(import.meta.resolve('./filesystem.mjs'))}
    const memory = new WebAssembly.Memory({ initial: 1, maximum: 2, shared: true })
    const filesystem = createWasiFilesystem({ version: 'preview1', preopens: { '/': '/' } }, memory)
    const { wasi } = filesystem
    wasi.initialize({ exports: { memory } })
    const view = new DataView(memory.buffer)
    function open (file) {
      const bytes = new TextEncoder().encode(file.slice(1))
      new Uint8Array(memory.buffer, 256, bytes.length).set(bytes)
      const result = wasi.wasiImport.path_open(3, 1, 256, bytes.length, 0, 0n, 0n, 0, 16)
      if (result !== 0) throw new Error('path_open failed: ' + result)
      return view.getUint32(16, true)
    }
    function isOpen (descriptor) {
      try {
        fs.fstatSync(descriptor)
        return true
      } catch (error) {
        if (error.code === 'EBADF') return false
        throw error
      }
    }
    const file = ${JSON.stringify(path.join(directory, 'file'))}
    wasi.wasiImport.fd_close(0)
    const reopened = open(file)
    const replaced = filesystem.resolveDescriptor(reopened)
    const moved = open(file)
    wasi.wasiImport.fd_renumber(1, moved)
    filesystem.close()
    process.stderr.write(JSON.stringify({ reopened, replaced: isOpen(replaced), stdout: isOpen(1), stderr: isOpen(2) }))
  `
  const child = spawnSync(process.execPath, ['--input-type=module', '--eval', script], {
    stdio: ['ignore', 'pipe', 'pipe'],
    encoding: 'utf8',
  })
  assert.equal(child.status, 0, child.stderr)
  assert.deepEqual(JSON.parse(child.stderr), { reopened: 0, replaced: false, stdout: true, stderr: true })
})

function writeStandardStreamProbe (directory, prelude = '') {
  const probe = path.join(directory, 'probe.mjs')
  fs.writeFileSync(probe, `
    import fs from 'node:fs'
    import { createWasiFilesystem } from ${JSON.stringify(import.meta.resolve('./filesystem.mjs'))}
    const memory = new WebAssembly.Memory({ initial: 1, maximum: 2, shared: true })
    const { wasi } = createWasiFilesystem({ version: 'preview1' }, memory)
    wasi.initialize({ exports: { memory } })
    ${prelude}
    const view = new DataView(memory.buffer)
    const result = wasi.wasiImport.fd_fdstat_get(1, 64)
    fs.writeSync(2, 'fdstat:' + JSON.stringify({ result, type: view.getUint8(64) }) + ':fdstat')
  `)
  return probe
}

test('a standard stream on a terminal keeps the runtime terminal type', { skip: process.platform !== 'linux' || spawnSync('script', ['--version']).status !== 0 }, context => {
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), 'pnpm-wasm-stdio-'))
  context.after(() => fs.rmSync(directory, { recursive: true, force: true }))
  const probe = writeStandardStreamProbe(directory)
  const child = spawnSync('script', ['-qec', '"$PROBE_NODE" "$PROBE_SCRIPT"', '/dev/null'], {
    env: { ...process.env, SHELL: '/bin/sh', PROBE_NODE: process.execPath, PROBE_SCRIPT: probe },
    stdio: ['ignore', 'pipe', 'pipe'],
    encoding: 'utf8',
  })
  assert.equal(child.status, 0, child.stderr)
  const report = child.stdout.slice(child.stdout.indexOf('fdstat:') + 7, child.stdout.indexOf(':fdstat'))
  assert.deepEqual(JSON.parse(report), { result: 0, type: 2 })
})

test('a standard stream that cannot be inspected keeps the runtime result', context => {
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), 'pnpm-wasm-stdio-'))
  context.after(() => fs.rmSync(directory, { recursive: true, force: true }))
  const probe = writeStandardStreamProbe(directory, 'fs.closeSync(1)')
  const child = spawnSync(process.execPath, [probe], { stdio: ['ignore', 'pipe', 'pipe'], encoding: 'utf8' })
  assert.equal(child.status, 0, child.stderr)
  const report = child.stderr.slice(child.stderr.indexOf('fdstat:') + 7, child.stderr.indexOf(':fdstat'))
  assert.deepEqual(JSON.parse(report), { result: 0, type: 2 })
})

test('a standard descriptor reopened after close keeps its runtime file type', context => {
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), 'pnpm-wasm-stdio-'))
  context.after(() => fs.rmSync(directory, { recursive: true, force: true }))
  const probe = path.join(directory, 'probe.mjs')
  fs.writeFileSync(probe, `
    import { createWasiFilesystem } from ${JSON.stringify(import.meta.resolve('./filesystem.mjs'))}
    const memory = new WebAssembly.Memory({ initial: 1, maximum: 2, shared: true })
    const { wasi } = createWasiFilesystem({ version: 'preview1', preopens: { '/': '/' } }, memory)
    wasi.initialize({ exports: { memory } })
    const view = new DataView(memory.buffer)
    wasi.wasiImport.fd_close(0)
    const bytes = new TextEncoder().encode('dev/null')
    new Uint8Array(memory.buffer, 256, bytes.length).set(bytes)
    const opened = wasi.wasiImport.path_open(3, 1, 256, bytes.length, 0, 0n, 0n, 0, 16)
    const descriptor = view.getUint32(16, true)
    wasi.wasiImport.fd_fdstat_get(descriptor, 64)
    process.stdout.write(JSON.stringify({ opened, descriptor, type: view.getUint8(64) }))
  `)
  const child = spawnSync(process.execPath, [probe], { stdio: ['ignore', 'pipe', 'pipe'], encoding: 'utf8' })
  assert.equal(child.status, 0, child.stderr)
  assert.deepEqual(JSON.parse(child.stdout), { opened: 0, descriptor: 0, type: 2 })
})

for (const shared of [false, true]) {
  test(`filesystem path decoding handles ${shared ? 'SharedArrayBuffer' : 'ArrayBuffer'}, memory growth, and UTF-8 errors`, context => {
    const directory = fs.mkdtempSync(path.join(os.tmpdir(), 'pnpm-wasm-decode-'))
    context.after(() => fs.rmSync(directory, { recursive: true, force: true }))
    const memory = new WebAssembly.Memory({ initial: 1, maximum: 2, shared })
    const { wasi, imports, close } = createWasiFilesystem({ version: 'preview1', preopens: { '/': '/' } }, memory)
    wasi.initialize({ exports: { memory } })
    context.after(close)
    const writeGuestBytes = (offset, value) => {
      const bytes = typeof value === 'string' ? new TextEncoder().encode(value) : value
      new Uint8Array(memory.buffer, offset, bytes.length).set(bytes)
      return [offset, bytes.length]
    }
    const file = path.join(directory, 'héllo-file')
    assert.equal(imports.create_new(...writeGuestBytes(64, file), 0o600, 16), 0)
    const descriptor = new DataView(memory.buffer).getUint32(16, true)
    assert.equal(wasi.wasiImport.fd_close(descriptor), 0)
    assert.equal(imports.lmode(...writeGuestBytes(64, file), 20), 0)
    assert.equal(new DataView(memory.buffer).getUint32(20, true) & 0o777, 0o600)

    // Grow memory so the underlying buffer changes, then decode invalid UTF-8 followed by a valid path and symlink.
    memory.grow(1)
    assert.equal(imports.lmode(...writeGuestBytes(65536, Uint8Array.of(0x2f, 0xff, 0xfe)), 20), errno.EIO)
    const target = path.join(directory, 'grown-tärget')
    const link = path.join(directory, 'grown-link')
    assert.equal(wasi.wasiImport.path_symlink(...writeGuestBytes(65536, target), 3, ...writeGuestBytes(70000, link)), 0)
    assert.equal(fs.readlinkSync(link), target)
    assert.equal(imports.lmode(memory.buffer.byteLength - 4, 16, 20), errno.EFAULT)

    // Exceed the 4096-byte shared scratch buffer for long guest paths and symlink targets.
    const longSegment = 'å'.repeat(2100)
    const longPath = `/${longSegment}/target`
    let observedLstatPath
    const lstatMock = context.mock.method(fs, 'lstatSync', file => {
      observedLstatPath = file
      return { mode: 0o100644 }
    })
    assert.equal(imports.lmode(...writeGuestBytes(65536, longPath), 20), 0)
    assert.equal(observedLstatPath, longPath)
    lstatMock.mock.restore()

    let observedSymlinkTarget
    const symlinkMock = context.mock.method(fs, 'symlinkSync', targetPath => {
      observedSymlinkTarget = targetPath
    })
    const longLink = path.join(directory, 'long-link')
    assert.equal(wasi.wasiImport.path_symlink(...writeGuestBytes(65536, longPath), 3, ...writeGuestBytes(75000, longLink)), 0)
    assert.equal(observedSymlinkTarget, longPath)
    symlinkMock.mock.restore()
  })
}
