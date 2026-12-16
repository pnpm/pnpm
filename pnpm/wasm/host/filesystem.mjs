import fs from 'node:fs'
import { Buffer } from 'node:buffer'
import path from 'node:path'
import process from 'node:process'
import { isatty } from 'node:tty'
import { TextDecoder, TextEncoder } from 'node:util'

import { WASI } from '@tybys/wasm-util'

import { createFileLocks } from './file-locks.mjs'
import { hasExecutableMode } from './executable-mode.mjs'
import { createPoll } from './poll.mjs'
import { errno } from './wasi-errno.mjs'

const wasiFileType = { unknown: 0, blockDevice: 1, directory: 3, regularFile: 4, socketStream: 6, symbolicLink: 7 }
const utf8Decoder = new TextDecoder('utf-8', { fatal: true })
const sharedUtf8Scratch = new Uint8Array(4096)
const readRights = 2n | 4n | 16n | 32n | 2097152n
const writeRights = readRights | 1n | 64n | 4194304n
// Node does not expose Linux O_PATH through fs.constants.
const linuxOPath = 0o10000000
const fdReaddirRight = 1n << 14n
// Node does not expose Darwin O_SEARCH through fs.constants.
const darwinOSearch = 0x40000000 | fs.constants.O_DIRECTORY

export function createWasiFilesystem (options, memory) {
  const locks = createFileLocks()
  const leases = createDescriptorLeases(locks)
  const sqliteFiles = new Map()
  const randomDevices = new Set()
  const descriptors = new Map([[0, 0], [1, 1], [2, 2]])
  const descriptorPaths = new Map()
  const readdirAllowed = new Set()
  const dirSnapshots = new Map()
  const inheritedStreams = new Map(descriptors)
  const rootDescriptor = Object.keys(options.preopens ?? {}).indexOf('/') + 3
  const state = { leases, sqliteFiles, randomDevices, descriptors, inheritedStreams, descriptorPaths, readdirAllowed, dirSnapshots, constructing: true, nextPreopen: 3 }
  const wasi = new WASI({ ...options, fs: createFilesystemAdapter(state) })
  const polling = createPoll(memory)
  wasi.wasiImport.poll_oneoff = polling.poll
  reportStandardStreamTypes(wasi, { memory, inheritedStreams })
  state.constructing = false
  const open = trackPathOpens(wasi, state, memory)
  trackAbsoluteSymlinks(wasi, state, { options, memory })
  trackDescriptorChanges(wasi, state)
  function resolveDescriptor (descriptor) {
    const native = descriptors.get(descriptor)
    if (native == null) throw Object.assign(new Error('Unknown WASI file descriptor'), { code: 'EBADF' })
    return native
  }
  trackDirectoryReads(wasi, state, memory, resolveDescriptor)
  const imports = createFilesystemImports({ memory, resolveDescriptor, open, rootDescriptor, options, locks, sqliteFiles })
  return { wasi, imports, resolveDescriptor, cancelPending: polling.close, acquireDescriptor (descriptor) {
    return leases.acquire(resolveDescriptor(descriptor))
  }, close () {
    polling.close()
    for (const descriptor of descriptors.keys()) {
      if (!inheritedStreams.has(descriptor)) wasi.wasiImport.fd_close(descriptor)
    }
  } }
}

// The WASI table registers the inherited standard streams as terminals, so
// the guest's `isatty` would be true for a pipe or a file. Report what the host
// stream is. `inheritedStreams` maps a guest descriptor that still holds an
// inherited stream to its host descriptor.
function reportStandardStreamTypes (wasi, { memory, inheritedStreams }) {
  const fdstatGet = wasi.wasiImport.fd_fdstat_get
  wasi.wasiImport.fd_fdstat_get = (descriptor, output) => {
    const result = fdstatGet(descriptor, output)
    const stream = inheritedStreams.get(descriptor)
    if (result !== 0 || stream === undefined || isatty(stream)) return result
    let metadata
    try {
      metadata = fs.fstatSync(stream)
    } catch {
      return result
    }
    new DataView(memory.buffer).setUint8(output >>> 0, standardStreamFileType(metadata))
    return result
  }
}

// A character device that is not a terminal, such as /dev/null, is reported
// as unknown: `isatty` would otherwise need seek and tell rights the table lacks.
function standardStreamFileType (metadata) {
  if (metadata.isFile()) return wasiFileType.regularFile
  if (metadata.isBlockDevice()) return wasiFileType.blockDevice
  if (metadata.isDirectory()) return wasiFileType.directory
  if (metadata.isSocket()) return wasiFileType.socketStream
  if (metadata.isSymbolicLink()) return wasiFileType.symbolicLink
  return wasiFileType.unknown
}

function trackPathOpens (wasi, state, memory) {
  const originalOpen = wasi.wasiImport.path_open
  function open (args, mode) {
    state.opening = { mode, follow: (args[1] & 1) !== 0 }
    try {
      new DataView(memory.buffer).getUint32(args[8] >>> 0, true)
      const result = originalOpen(...args)
      if (result === 0) {
        const descriptor = new DataView(memory.buffer).getUint32(args[8], true)
        state.descriptors.set(descriptor, state.opening.descriptor)
        state.descriptorPaths.set(descriptor, state.opening.path)
        if ((BigInt(args[5]) & fdReaddirRight) !== 0n) state.readdirAllowed.add(descriptor)
      }
      return result
    } catch (error) {
      return errorNumber(error)
    } finally {
      state.opening = undefined
    }
  }
  wasi.wasiImport.path_open = (...args) => open(args)
  return open
}

function trackAbsoluteSymlinks (wasi, state, { options, memory }) {
  const symlink = wasi.wasiImport.path_symlink
  wasi.wasiImport.path_symlink = (target, length, descriptor, link, linkLength) => {
    if (options.preopens?.['/'] !== '/' || new Uint8Array(memory.buffer)[target >>> 0] !== 47) {
      return symlink(target, length, descriptor, link, linkLength)
    }
    try {
      state.symlinkTarget = decodeGuestUtf8(memory, target, length)
      return symlink(target + 1, length - 1, descriptor, link, linkLength)
    } catch (error) {
      return errorNumber(error)
    } finally {
      state.symlinkTarget = undefined
    }
  }
}

function createFilesystemAdapter (state) {
  const { leases, sqliteFiles, randomDevices, descriptors } = state
  return {
    ...fs,
    closeSync (descriptor) {
      randomDevices.delete(descriptor)
      leases.close(descriptor)
    },
    readSync (descriptor, buffer, offset, length, position) {
      if (!randomDevices.has(descriptor)) return fs.readSync(descriptor, buffer, offset, length, position)
      // WebContainer random devices use WebCrypto, which rejects shared views.
      const temporary = Buffer.alloc(Math.min(length, 65536))
      const count = fs.readSync(descriptor, temporary, 0, temporary.length, position)
      buffer.set(temporary.subarray(0, count), offset)
      return count
    },
    openSync (file, flags, mode) {
      if (state.opening && !state.opening.follow) flags |= fs.constants.O_NOFOLLOW
      const database = sqliteFiles.get(file)
      const sqliteMode = database ? fs.statSync(database).mode & 0o777 : undefined
      const descriptor = fs.openSync(file, flags, state.opening?.mode ?? sqliteMode ?? mode)
      if (file === '/dev/urandom' || file === '/dev/random') randomDevices.add(descriptor)
      if (state.constructing) {
        const guestDescriptor = state.nextPreopen++
        descriptors.set(guestDescriptor, descriptor)
        state.descriptorPaths.set(guestDescriptor, file)
        state.readdirAllowed.add(guestDescriptor)
      } else if (state.opening) {
        state.opening.descriptor = descriptor
        state.opening.path = file
      }
      return descriptor
    },
    symlinkSync (target, file, ...args) {
      fs.symlinkSync(state.symlinkTarget ?? target, file, ...args)
    },
    readlinkSync (file, ...args) {
      const target = fs.readlinkSync(file, ...args)
      return state.opening?.follow ? path.resolve(path.dirname(file), target) : target
    },
  }
}

function createDescriptorLeases (locks) {
  const active = new Map()
  function close (descriptor) {
    const state = active.get(descriptor)
    if (state) {
      state.closed = true
      return
    }
    fs.closeSync(descriptor)
    locks.release(descriptor)
  }
  return { close, acquire (descriptor) {
    let state = active.get(descriptor)
    if (!state) {
      state = { count: 0, closed: false }
      active.set(descriptor, state)
    }
    state.count++
    let released = false
    return { fd: descriptor, release () {
      if (released) return
      released = true
      if (--state.count !== 0) return
      active.delete(descriptor)
      if (state.closed) close(descriptor)
    } }
  } }
}

function trackDescriptorChanges (wasi, state) {
  const { descriptors, inheritedStreams, descriptorPaths, readdirAllowed, dirSnapshots } = state
  const close = wasi.wasiImport.fd_close
  wasi.wasiImport.fd_close = descriptor => {
    if (!descriptors.has(descriptor)) return errno.EBADF
    const result = close(descriptor)
    if (result === 0) {
      descriptors.delete(descriptor)
      descriptorPaths.delete(descriptor)
      readdirAllowed.delete(descriptor)
      dirSnapshots.delete(descriptor)
      inheritedStreams.delete(descriptor)
    }
    return result
  }
  const renumber = wasi.wasiImport.fd_renumber
  wasi.wasiImport.fd_renumber = (source, destination) => {
    if (!descriptors.has(source) || !descriptors.has(destination)) return errno.EBADF
    const result = renumber(source, destination)
    if (result === 0 && source !== destination) {
      descriptors.set(destination, descriptors.get(source))
      descriptors.delete(source)
      descriptorPaths.set(destination, descriptorPaths.get(source))
      descriptorPaths.delete(source)
      if (readdirAllowed.has(source)) readdirAllowed.add(destination)
      else readdirAllowed.delete(destination)
      readdirAllowed.delete(source)
      if (dirSnapshots.has(source)) dirSnapshots.set(destination, dirSnapshots.get(source))
      else dirSnapshots.delete(destination)
      dirSnapshots.delete(source)
      moveInheritedStream(inheritedStreams, source, destination)
    }
    return result
  }
  const setRights = wasi.wasiImport.fd_fdstat_set_rights
  wasi.wasiImport.fd_fdstat_set_rights = (descriptor, rightsBase, rightsInheriting) => {
    const result = setRights(descriptor, rightsBase, rightsInheriting)
    if (result === 0 && (BigInt(rightsBase) & fdReaddirRight) === 0n) {
      readdirAllowed.delete(descriptor)
    }
    return result
  }
}

function trackDirectoryReads (wasi, state, memory, resolveDescriptor) {
  const encoder = new TextEncoder()
  wasi.wasiImport.fd_readdir = (descriptor, buf, bufLength, cookie, bufused) => {
    const bufPointer = buf >>> 0
    const maxLength = bufLength >>> 0
    const usedPointer = bufused >>> 0
    try {
      if (!state.descriptors.has(descriptor)) return errno.EBADF
      if (!state.readdirAllowed.has(descriptor)) return errno.ENOTCAPABLE
      if (!fs.fstatSync(resolveDescriptor(descriptor)).isDirectory()) return errno.ENOTDIR
      const directoryPath = state.descriptorPaths.get(descriptor)
      if (!directoryPath) return errno.EBADF
      const startCookie = BigInt(cookie)
      if (startCookie < 0n) return errno.EINVAL
      const view = new DataView(memory.buffer)
      view.getUint32(usedPointer, true)
      if (maxLength > 0) view.getUint8(bufPointer + maxLength - 1)
      let snapshot = state.dirSnapshots.get(descriptor)
      if (startCookie === 0n || !snapshot) {
        snapshot = readDirectorySnapshot(directoryPath, encoder)
        state.dirSnapshots.set(descriptor, snapshot)
      }
      let bufferUsed = 0
      const heap = new Uint8Array(memory.buffer)
      for (let index = Number(startCookie); index < snapshot.length && bufferUsed < maxLength; index++) {
        const entry = snapshot[index]
        const chunk = entry.subarray(0, Math.min(entry.length, maxLength - bufferUsed))
        heap.set(chunk, bufPointer + bufferUsed)
        bufferUsed += chunk.byteLength
      }
      view.setUint32(usedPointer, bufferUsed, true)
      return 0
    } catch (error) {
      return errorNumber(error)
    }
  }
}

function readDirectorySnapshot (directoryPath, encoder) {
  const entries = fs.readdirSync(directoryPath, { withFileTypes: true })
  const snapshot = []
  for (const entry of entries) {
    let stats
    try {
      stats = fs.lstatSync(path.join(directoryPath, entry.name), { bigint: true })
    } catch (error) {
      if (error.code === 'ENOENT') continue
      throw error
    }
    const nameBytes = encoder.encode(entry.name)
    const record = new Uint8Array(24 + nameBytes.byteLength)
    const recordView = new DataView(record.buffer)
    recordView.setBigUint64(0, BigInt(snapshot.length + 1), true)
    recordView.setBigUint64(8, stats.ino ?? 0n, true)
    recordView.setUint32(16, nameBytes.byteLength, true)
    recordView.setUint8(20, wasiDirectoryFileType(entry, stats))
    record.set(nameBytes, 24)
    snapshot.push(record)
  }
  return snapshot
}

function wasiDirectoryFileType (entry, stats) {
  if (entry.isFile() || stats.isFile()) return 4
  if (entry.isDirectory() || stats.isDirectory()) return 3
  if (entry.isSymbolicLink() || stats.isSymbolicLink()) return 7
  if (entry.isCharacterDevice() || stats.isCharacterDevice()) return 2
  if (entry.isBlockDevice() || stats.isBlockDevice()) return 1
  if (entry.isSocket() || stats.isSocket()) return 6
  return 0
}

function moveInheritedStream (inheritedStreams, source, destination) {
  if (inheritedStreams.has(source)) {
    inheritedStreams.set(destination, inheritedStreams.get(source))
  } else {
    inheritedStreams.delete(destination)
  }
  inheritedStreams.delete(source)
}

function createFilesystemImports ({ memory, resolveDescriptor, open, rootDescriptor, options, locks, sqliteFiles }) {
  function guestPath (pointer, length) {
    const value = decodeGuestUtf8(memory, pointer, length)
    if (!value.startsWith('/') || value.includes('\0')) throw Object.assign(new Error('Expected an absolute guest path'), { code: 'EINVAL' })
    const root = options.preopens?.['/']
    if (root !== '/') throw Object.assign(new Error('Filesystem extensions require the host root preopen'), { code: 'EACCES' })
    return path.resolve(root, `.${value}`)
  }
  function descendantComponents (directory, template) {
    const suffix = path.relative(template, directory)
    if (!suffix || suffix === '..' || suffix.startsWith(`..${path.sep}`) || path.isAbsolute(suffix)) {
      throw Object.assign(new Error('Permission target is not below its template'), { code: 'EINVAL' })
    }
    return suffix.split(path.sep)
  }
  return {
    ...createOpenImports({ options, rootDescriptor, open }),
    grant_directory_mode_beneath (pointer, length, templatePointer, templateLength, extra) {
      if (extra < 0 || extra > 0o7777) return errno.EINVAL
      try {
        const directory = guestPath(pointer, length)
        const template = guestPath(templatePointer, templateLength)
        const components = descendantComponents(directory, template)
        if (process.platform === 'linux' && !('webcontainer' in process.versions) && fs.existsSync('/proc/self/fd')) {
          let descriptor = fs.openSync(template, linuxOPath | fs.constants.O_DIRECTORY)
          try {
            for (const component of components) {
              const child = fs.openSync(`/proc/self/fd/${descriptor}/${component}`, linuxOPath | fs.constants.O_DIRECTORY | fs.constants.O_NOFOLLOW)
              fs.closeSync(descriptor)
              descriptor = child
            }
            const metadata = fs.fstatSync(descriptor)
            if (metadata.uid !== process.getuid()) return errno.EACCES
            const current = metadata.mode & 0o7777
            if ((current | extra) !== current) fs.chmodSync(`/proc/self/fd/${descriptor}`, current | extra)
            return 0
          } finally {
            fs.closeSync(descriptor)
          }
        }
        return grantVerifiedDirectoryMode(template, components, extra)
      } catch (error) {
        return errorNumber(error)
      }
    },
    try_lock (descriptor, exclusive) {
      try { return locks.tryLock(resolveDescriptor(descriptor), exclusive !== 0) } catch (error) { return errorNumber(error) }
    },
    sqlite_register: checked((pointer, length, registered) => {
      const database = guestPath(pointer, length)
      for (const suffix of ['-journal', '-wal', '-shm']) {
        const file = database + suffix
        if (registered) sqliteFiles.set(file, database)
        else sqliteFiles.delete(file)
      }
    }),
    path_access_executable: checked((pointer, length) => executableAccess(guestPath(pointer, length))),
    check_owner: checked(descriptor => {
      if (fs.fstatSync(resolveDescriptor(descriptor)).uid !== process.getuid()) {
        throw Object.assign(new Error('WASM SQLite stores must belong to the current user'), { code: 'EACCES' })
      }
    }),
    fchmod: checked((descriptor, mode) => fs.fchmodSync(resolveDescriptor(descriptor), mode)),
    fmode: checked((descriptor, output) => {
      new DataView(memory.buffer).setUint32(output >>> 0, fs.fstatSync(resolveDescriptor(descriptor)).mode, true)
    }),
    lmode: checked((pointer, length, output) => {
      new DataView(memory.buffer).setUint32(output >>> 0, fs.lstatSync(guestPath(pointer, length)).mode, true)
    }),
    umask () { return process.umask() },
    uid () { return process.getuid() },
    secure_directory: checked((pointer, length) => secureDirectory(guestPath(pointer, length))),
  }
}

function executableAccess (file) {
  fs.accessSync(file, fs.constants.X_OK)
  // WebContainer accessSync ignores X_OK, although stat exposes permission bits.
  if (!hasExecutableMode(fs.statSync(file))) {
    throw Object.assign(new Error(`File is not executable: ${file}`), { code: 'EACCES' })
  }
}

function secureDirectory (directory) {
  fs.mkdirSync(directory, { recursive: true, mode: 0o700 })
  const descriptor = fs.openSync(directory, fs.constants.O_RDONLY | fs.constants.O_DIRECTORY | fs.constants.O_NOFOLLOW)
  try {
    const metadata = fs.fstatSync(descriptor)
    if (metadata.uid !== process.getuid()) throw Object.assign(new Error('Lock directory has a different owner'), { code: 'EACCES' })
    fs.fchmodSync(descriptor, 0o700)
  } finally {
    fs.closeSync(descriptor)
  }
}

function grantVerifiedDirectoryMode (template, components, extra) {
  const walked = []
  let current = template
  for (const component of components) {
    current = path.join(current, component)
    const metadata = fs.lstatSync(current, { bigint: true })
    if (metadata.isSymbolicLink()) return errno.ELOOP
    if (!metadata.isDirectory()) return errno.ENOTDIR
    walked.push({ path: current, dev: metadata.dev, ino: metadata.ino })
  }
  const target = walked[walked.length - 1]
  const verified = fs.lstatSync(target.path, { bigint: true })
  if (verified.isSymbolicLink() || verified.dev !== target.dev || verified.ino !== target.ino) return errno.ELOOP
  if (!verified.isDirectory()) return errno.ENOTDIR
  const uid = process.getuid?.()
  if (uid !== undefined && Number(verified.uid) !== uid) return errno.EACCES
  const mode = Number(verified.mode) & 0o7777
  const merged = mode | extra
  if (merged === mode) return walkedPathChanged(walked) ? errno.ELOOP : 0
  let descriptor
  try {
    descriptor = openDirectoryHandle(target.path)
    const opened = fs.fstatSync(descriptor, { bigint: true })
    if (!opened.isDirectory()) return errno.ENOTDIR
    if (opened.dev !== verified.dev || opened.ino !== verified.ino) return errno.ELOOP
    if (uid !== undefined && Number(opened.uid) !== uid) return errno.EACCES
    if (walkedPathChanged(walked)) return errno.ELOOP
    const openedMode = Number(opened.mode) & 0o7777
    const openedMerged = openedMode | extra
    if (openedMerged === openedMode) return 0
    fs.fchmodSync(descriptor, openedMerged)
    let changedMode
    try {
      changedMode = Number(fs.fstatSync(descriptor, { bigint: true }).mode) & 0o7777
    } catch (error) {
      restoreDirectoryMode(descriptor, openedMode)
      return errorNumber(error)
    }
    if (changedMode !== openedMerged) {
      restoreDirectoryMode(descriptor, openedMode)
      return errno.ENOTSUP
    }
    if (walkedPathChanged(walked)) {
      restoreDirectoryMode(descriptor, openedMode)
      return errno.ELOOP
    }
    return 0
  } catch (error) {
    if (error.code === 'EACCES') return walkedPathChanged(walked) ? errno.ELOOP : errno.ENOTSUP
    return errorNumber(error)
  } finally {
    if (descriptor !== undefined) fs.closeSync(descriptor)
  }
}

// WebContainer's `O_PATH` needs no permission on the directory. `O_RDONLY`
// needs read permission, so Darwin retries with `O_SEARCH`, which needs search.
function openDirectoryHandle (directory) {
  const flags = fs.constants.O_DIRECTORY | fs.constants.O_NOFOLLOW
  if (process.platform === 'linux' && 'webcontainer' in process.versions) {
    return fs.openSync(directory, linuxOPath | flags)
  }
  try {
    return fs.openSync(directory, fs.constants.O_RDONLY | flags)
  } catch (error) {
    if (error.code !== 'EACCES' || process.platform !== 'darwin') throw error
    return fs.openSync(directory, darwinOSearch | flags)
  }
}

function restoreDirectoryMode (descriptor, mode) {
  try {
    fs.fchmodSync(descriptor, mode)
    return true
  } catch {
    return false
  }
}

function walkedPathChanged (walked) {
  return walked.some(entry => {
    let metadata
    try {
      metadata = fs.lstatSync(entry.path, { bigint: true })
    } catch {
      return true
    }
    return metadata.isSymbolicLink() || metadata.dev !== entry.dev || metadata.ino !== entry.ino
  })
}

function createOpenImports ({ options, rootDescriptor, open }) {
  return {
    create_new (pointer, length, mode, output) {
      if (mode < 0 || mode > 0o7777) return errno.EINVAL
      if (options.preopens?.['/'] !== '/') return errno.EACCES
      return open([rootDescriptor, 0, pointer, length, 1 | 4, writeRights, 0n, 0, output], mode)
    },
    open_nofollow (pointer, length, output) {
      if (options.preopens?.['/'] !== '/') return errno.EACCES
      return open([rootDescriptor, 0, pointer, length, 0, readRights, 0n, 4, output])
    },
    open_lock (pointer, length, output) {
      if (options.preopens?.['/'] !== '/') return errno.EACCES
      return open([rootDescriptor, 0, pointer, length, 0, writeRights, 0n, 4, output])
    },
  }
}

function checked (operation) {
  return (...args) => {
    try {
      operation(...args)
      return 0
    } catch (error) {
      return errorNumber(error)
    }
  }
}

function errorNumber (error) {
  if (error instanceof RangeError) return errno.EFAULT
  return errno[error.code] ?? errno.EIO
}

function decodeGuestUtf8 (memory, pointer, length) {
  const view = new Uint8Array(memory.buffer, pointer >>> 0, length >>> 0)
  if (view.buffer instanceof ArrayBuffer) return utf8Decoder.decode(view)
  if (view.byteLength <= sharedUtf8Scratch.length) {
    const copy = sharedUtf8Scratch.subarray(0, view.byteLength)
    copy.set(view)
    return utf8Decoder.decode(copy)
  }
  return utf8Decoder.decode(view.slice())
}
