import { Buffer } from 'node:buffer'
import { types } from 'node:util'

import { createHostServices } from './operations.mjs'
import { RESPONSE_CAPACITY } from './protocol.mjs'

const textEncoder = new TextEncoder()
const seenObjects = new Set()
const useNativeReplacer = Symbol('useNativeReplacer')
const uint8ArrayReplacer = (_key, value) => value instanceof Uint8Array ? Array.from(value) : value

export function createGuestOperations (services = createHostServices()) {
  const pending = new Map()
  const completed = []
  const waiters = []
  const inFlight = new Set()
  const cleanupErrors = []
  let nextId = 1
  let closed = false

  function start (request) {
    if (closed || nextId > 0x7fffffff) return -2
    const id = nextId++
    const entry = { controller: new AbortController(), response: null, operation: request.operation, result: null }
    pending.set(id, entry)
    const task = Promise.resolve().then(() => services.dispatch(request, { signal: entry.controller.signal })).then(
      value => settle(id, entry, { ok: true, value }),
      error => settle(id, entry, { ok: false, error: { message: error.message, code: errorCode(error) } }),
    )
    track(task)
    return id
  }

  function track (task) {
    inFlight.add(task)
    task.then(() => inFlight.delete(task), error => {
      inFlight.delete(task)
      cleanupErrors.push(error)
    })
  }

  async function releaseResult (operation, result) {
    if (!result?.ok) return
    const handles = ['network.request', 'upload.create', 'terminal.open'].includes(operation) ? [result.value.handle]
      : ['process.spawn', 'shell.spawn'].includes(operation) ? [result.value.stdout, result.value.stderr, result.value.handle] : []
    await Promise.all(handles.filter(handle => handle != null)
      .map(handle => services.dispatch({ operation: 'resource.close', handle })))
  }

  async function settle (id, entry, result) {
    if (!pending.has(id)) return closed ? undefined : releaseResult(entry.operation, result)
    if (result.ok && entry.operation === 'stream.read' && result.value != null) {
      if (result.value.done) {
        result.value = { done: true }
      } else if (result.value.bytes instanceof Uint8Array) {
        entry.binary = result.value.bytes
        result.value = { done: false }
        result.binaryLength = entry.binary.length
      }
    }
    let bytes
    try {
      bytes = serializeResult(entry.operation, result)
      if (bytes.length > RESPONSE_CAPACITY) throw new Error('WASM host response exceeds the transfer limit')
    } catch (error) {
      try {
        await releaseResult(entry.operation, result)
      } catch (cleanupError) {
        cleanupErrors.push(cleanupError)
      }
      result = { ok: false, error: { message: error.message } }
      bytes = textEncoder.encode(JSON.stringify(result))
    }
    if (!pending.has(id)) return
    entry.result = result
    entry.response = bytes
    const waiter = waiters.shift()
    if (waiter) waiter(id)
    else completed.push(id)
  }

  async function dispatch (method, args) {
    switch (method) {
    case 'start': return start(args[0])
    case 'length': return pending.get(args[0])?.response?.length ?? (pending.has(args[0]) ? -1 : -2)
    case 'read': {
      const entry = pending.get(args[0])
      if (!entry?.response || entry.response.length > args[1]) return -2
      if (!entry.binary) pending.delete(args[0])
      return entry.response
    }
    case 'read-binary': {
      const entry = pending.get(args[0])
      if (!entry?.binary || entry.binary.length > args[1]) return -2
      pending.delete(args[0])
      return entry.binary
    }
    case 'cancel': {
      const entry = pending.get(args[0])
      pending.delete(args[0])
      entry?.controller.abort()
      if (entry?.result) {
        try {
          await releaseResult(entry.operation, entry.result)
        } catch (cleanupError) {
          cleanupErrors.push(cleanupError)
        }
      }
      return 0
    }
    case 'close-resource': {
      try {
        await services.dispatch({ operation: 'resource.close', handle: args[0] })
        return 0
      } catch {
        return -1
      }
    }
    case 'wait': {
      while (completed.length > 0) {
        const id = completed.shift()
        if (pending.has(id)) return id
      }
      return closed ? 0 : new Promise(resolve => waiters.push(resolve))
    }
    default: throw new Error(`Unknown guest operation: ${method}`)
    }
  }

  return {
    dispatch,
    attach (worker) {
      const listener = message => {
        if (!message.pnpmHostRpc) return
        const { method, args, buffer } = message.pnpmHostRpc
        respond(buffer, dispatch(method, args)).catch(error => worker.emit('error', error))
      }
      worker.on('message', listener)
      return () => worker.off('message', listener)
    },
    async close () {
      closed = true
      for (const entry of pending.values()) entry.controller.abort()
      pending.clear()
      for (const waiter of waiters.splice(0)) waiter(0)
      try {
        await services.close()
      } finally {
        await Promise.allSettled([...inFlight])
      }
      if (cleanupErrors.length) throw new AggregateError(cleanupErrors, 'Failed to clean up cancelled WASM operations')
    },
  }
}

async function respond (buffer, response) {
  const header = new Int32Array(buffer, 0, 3)
  Atomics.store(header, 1, -2)
  Atomics.store(header, 2, 0)
  try {
    const value = await response
    if (value instanceof Uint8Array) {
      new Uint8Array(buffer, 12).set(value)
      Atomics.store(header, 1, value.length)
      Atomics.store(header, 2, value.length)
    } else {
      Atomics.store(header, 1, value)
      Atomics.store(header, 2, 0)
    }
  } finally {
    Atomics.store(header, 0, 1)
    Atomics.notify(header, 0)
  }
}

function errorCode (error) {
  const code = error.code ?? error.cause?.code
  return typeof code === 'string' ? code : undefined
}

function serializeResult (operation, result) {
  if (
    !result.ok ||
    (operation === 'stream.read' && (result.value?.done || result.binaryLength != null)) ||
    result.value === null ||
    typeof result.value !== 'object'
  ) {
    return textEncoder.encode(JSON.stringify(result))
  }
  let normalized
  try {
    normalized = replaceUint8Arrays(result.value)
  } catch (error) {
    seenObjects.clear()
    if (error === useNativeReplacer) return textEncoder.encode(JSON.stringify(result, uint8ArrayReplacer))
    throw error
  }
  seenObjects.clear()
  const payload = normalized === result.value ? result : { ...result, value: normalized }
  return textEncoder.encode(JSON.stringify(payload))
}

function replaceUint8Arrays (value) {
  if (value === null || typeof value !== 'object') return value
  if (types.isProxy(value)) throw useNativeReplacer
  if (value instanceof Date || Buffer.isBuffer(value)) {
    if (Object.getOwnPropertyDescriptor(value, 'toJSON')) throw useNativeReplacer
    return value
  }
  if (hasToJsonHook(value)) throw useNativeReplacer
  if (value instanceof Number || value instanceof String || value instanceof Boolean) throw useNativeReplacer
  if (value instanceof Uint8Array) return Array.from(value)
  if (seenObjects.has(value)) throw new TypeError('Converting circular structure to JSON')
  seenObjects.add(value)
  const converted = Array.isArray(value)
    ? replaceArrayUint8Arrays(value)
    : replaceObjectUint8Arrays(value)
  seenObjects.delete(value)
  return converted
}

function hasToJsonHook (value) {
  let current = value
  while (current !== null && current !== Object.prototype && current !== Array.prototype) {
    if (types.isProxy(current)) return true
    const descriptor = Object.getOwnPropertyDescriptor(current, 'toJSON')
    if (descriptor) return descriptor.get !== undefined || typeof descriptor.value === 'function'
    current = Object.getPrototypeOf(current)
  }
  return false
}

function replaceArrayUint8Arrays (items) {
  let copy = null
  for (let index = 0; index < items.length; index++) {
    const descriptor = Object.getOwnPropertyDescriptor(items, index)
    if (descriptor?.get !== undefined) throw useNativeReplacer
    const item = items[index]
    const converted = item !== null && typeof item === 'object' ? replaceUint8Arrays(item) : item
    if (copy === null && converted === item) continue
    if (copy === null) copy = copyPrefixElements(items, index)
    copy.push(converted)
  }
  return copy ?? items
}

function copyPrefixElements (items, count) {
  const copy = []
  for (let index = 0; index < count; index++) {
    copy.push(items[index])
  }
  return copy
}

function replaceObjectUint8Arrays (object) {
  const keys = Object.keys(object)
  let copy = null
  for (let index = 0; index < keys.length; index++) {
    const key = keys[index]
    const descriptor = Object.getOwnPropertyDescriptor(object, key)
    if (!descriptor) continue
    if (descriptor.get !== undefined) throw useNativeReplacer
    const property = object[key]
    const converted = property !== null && typeof property === 'object' ? replaceUint8Arrays(property) : property
    if (copy === null && converted === property) continue
    if (copy === null) copy = copyPrefixProperties(object, keys, index)
    copy[key] = converted
  }
  return copy ?? object
}

function copyPrefixProperties (object, keys, count) {
  const copy = Object.create(null)
  for (let index = 0; index < count; index++) {
    const key = keys[index]
    copy[key] = object[key]
  }
  return copy
}
