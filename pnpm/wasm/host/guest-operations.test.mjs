import assert from 'node:assert/strict'
import { once } from 'node:events'
import { test } from 'node:test'
import { Worker } from 'node:worker_threads'

import { createGuestOperations } from './guest-operations.mjs'

test('guest imports transfer an asynchronous response through a worker without polling', async () => {
  const services = createGuestOperations({
    async dispatch (request) {
      assert.deepEqual(request, { operation: 'echo', text: 'héllo' })
      await new Promise(resolve => setTimeout(resolve, 10))
      return { bytes: Uint8Array.of(0, 128, 255) }
    },
    async close () {},
  })
  const importsUrl = new URL('./guest-imports.mjs', import.meta.url).href
  const source = `
    const { parentPort } = require('node:worker_threads');
    (async () => {
      const { createGuestImports } = await import(${JSON.stringify(importsUrl)});
      const memory = new WebAssembly.Memory({ initial: 1 });
      const imports = createGuestImports(memory, message => parentPort.postMessage(message));
      const request = new TextEncoder().encode(JSON.stringify({ operation: 'echo', text: 'héllo' }));
      new Uint8Array(memory.buffer).set(request);
      const id = imports.operation_start(0, request.length);
      const completed = imports.wait_completion();
      const length = imports.response_len(id);
      const copied = imports.response_read(id, 0, length);
      const response = JSON.parse(new TextDecoder().decode(new Uint8Array(memory.buffer, 0, copied)));
      parentPort.postMessage({ result: { id, completed, length, copied, response } });
    })().catch(error => { throw error });
  `
  const worker = new Worker(source, { eval: true })
  services.attach(worker)
  try {
    const result = await new Promise((resolve, reject) => {
      worker.on('error', reject)
      worker.on('message', message => { if (message.result) resolve(message.result) })
    })
    assert.equal(result.id, result.completed)
    assert.equal(result.length, result.copied)
    assert.deepEqual(result.response, { ok: true, value: { bytes: [0, 128, 255] } })
  } finally {
    await worker.terminate()
    await services.close()
  }
})

test('stream chunks cross the host boundary as binary data', async () => {
  const expected = Uint8Array.from({ length: 64 * 1024 }, (_, index) => index & 255)
  const services = createGuestOperations({
    async dispatch (request) {
      assert.deepEqual(request, { operation: 'stream.read', handle: 3 })
      return { done: false, bytes: expected }
    },
    async close () {},
  })
  const importsUrl = new URL('./guest-imports.mjs', import.meta.url).href
  const source = `
    const { parentPort } = require('node:worker_threads');
    (async () => {
      const { createGuestImports } = await import(${JSON.stringify(importsUrl)});
      const memory = new WebAssembly.Memory({ initial: 2 });
      const imports = createGuestImports(memory, message => parentPort.postMessage(message));
      const request = new TextEncoder().encode(JSON.stringify({ operation: 'stream.read', handle: 3 }));
      new Uint8Array(memory.buffer).set(request);
      const id = imports.operation_start(0, request.length);
      imports.wait_completion();
      const metadataLength = imports.response_len(id);
      const metadataBytes = new Uint8Array(memory.buffer, 1024, metadataLength);
      imports.response_read(id, 1024, metadataLength);
      const metadata = JSON.parse(new TextDecoder().decode(metadataBytes));
      const binaryLength = metadata.binaryLength;
      const copied = imports.response_binary_read(id, 4096, binaryLength);
      const bytes = Array.from(new Uint8Array(memory.buffer, 4096, copied));
      parentPort.postMessage({ result: { metadata, binaryLength, copied, bytes } });
    })().catch(error => { throw error });
  `
  const worker = new Worker(source, { eval: true })
  services.attach(worker)
  try {
    const result = await new Promise((resolve, reject) => {
      worker.on('error', reject)
      worker.on('message', message => { if (message.result) resolve(message.result) })
    })
    assert.deepEqual(result.metadata, { ok: true, value: { done: false }, binaryLength: expected.length })
    assert.equal(result.binaryLength, expected.length)
    assert.equal(result.copied, expected.length)
    assert.deepEqual(Uint8Array.from(result.bytes), expected)
  } finally {
    await worker.terminate()
    await services.close()
  }
})

test('guest imports transfer request bytes as binary data', async () => {
  const expected = Uint8Array.from({ length: 64 * 1024 }, (_, index) => index & 255)
  const services = createGuestOperations({
    async dispatch (request) {
      assert.equal(request.operation, 'upload.write')
      assert.deepEqual(Object.keys(request).sort(), ['binary', 'handle', 'operation'])
      assert.ok(request.binary instanceof Uint8Array)
      assert.deepEqual(request.binary, expected)
      return { written: request.binary.length }
    },
    async close () {},
  })
  const importsUrl = new URL('./guest-imports.mjs', import.meta.url).href
  const source = `
    const { parentPort } = require('node:worker_threads');
    (async () => {
      const { createGuestImports } = await import(${JSON.stringify(importsUrl)});
      const memory = new WebAssembly.Memory({ initial: 4 });
      const imports = createGuestImports(memory, message => parentPort.postMessage(message));
      const request = new TextEncoder().encode(JSON.stringify({ operation: 'upload.write', handle: 3 }));
      new Uint8Array(memory.buffer).set(request);
      const binary = new Uint8Array(memory.buffer, 1024, 65536);
      for (let index = 0; index < binary.length; index++) binary[index] = index & 255;
      const id = imports.operation_start(0, request.length, 1024, binary.length);
      imports.wait_completion();
      const length = imports.response_len(id);
      const copied = imports.response_read(id, 131072, length);
      const response = JSON.parse(new TextDecoder().decode(new Uint8Array(memory.buffer, 131072, copied)));
      parentPort.postMessage({ result: response });
    })().catch(error => { throw error });
  `
  const worker = new Worker(source, { eval: true })
  services.attach(worker)
  try {
    const response = await new Promise((resolve, reject) => {
      worker.on('error', reject)
      worker.on('message', message => { if (message.result) resolve(message.result) })
    })
    assert.deepEqual(response, { ok: true, value: { written: expected.length } })
  } finally {
    await worker.terminate()
    await services.close()
  }
})

test('stream end markers use only the JSON control response', async () => {
  const services = createGuestOperations({
    async dispatch () { return { done: true, bytes: new Uint8Array() } },
    async close () {},
  })
  try {
    const id = await services.dispatch('start', [{ operation: 'stream.read' }])
    assert.equal(await services.dispatch('wait', []), id)
    const length = await services.dispatch('length', [id])
    const metadata = JSON.parse(new TextDecoder().decode(await services.dispatch('read', [id, length])))
    assert.deepEqual(metadata, { ok: true, value: { done: true } })
    assert.equal(await services.dispatch('read-binary', [id, 0]), -2)
  } finally {
    await services.close()
  }
})

test('cancellation aborts a pending operation and shutdown wakes a waiting completion pump', async () => {
  let signal
  const services = createGuestOperations({
    async dispatch (_request, options) {
      signal = options.signal
      await once(signal, 'abort')
      throw new Error('aborted')
    },
    async close () {},
  })
  const id = await services.dispatch('start', [{ operation: 'pending' }])
  await services.dispatch('cancel', [id])
  assert.equal(signal.aborted, true)
  assert.equal(await services.dispatch('length', [id]), -2)
  const waiting = services.dispatch('wait', [])
  await services.close()
  assert.equal(await waiting, 0)
})

test('errors cross the guest boundary with their code and message', async () => {
  const services = createGuestOperations({
    async dispatch () { throw Object.assign(new Error('missing program'), { code: 'ENOENT' }) },
    async close () {},
  })
  try {
    const id = await services.dispatch('start', [{ operation: 'failure' }])
    assert.equal(await services.dispatch('wait', []), id)
    const length = await services.dispatch('length', [id])
    const bytes = await services.dispatch('read', [id, length])
    assert.deepEqual(JSON.parse(new TextDecoder().decode(bytes)), {
      ok: false, error: { message: 'missing program', code: 'ENOENT' },
    })
    assert.equal(await services.dispatch('length', [id]), -2)
  } finally {
    await services.close()
  }
})

test('a resource created after cancellation is closed before shutdown', async () => {
  let resolveRequest
  const closed = []
  const services = createGuestOperations({
    async dispatch (request) {
      if (request.operation === 'resource.close') {
        closed.push(request.handle)
        return
      }
      return new Promise(resolve => { resolveRequest = resolve })
    },
    async close () {},
  })
  const id = await services.dispatch('start', [{ operation: 'network.request' }])
  await services.dispatch('cancel', [id])
  resolveRequest({ handle: 7 })
  await new Promise(resolve => setImmediate(resolve))
  assert.deepEqual(closed, [7])
  await services.close()
})

test('shutdown kills a child before waiting for its pending process.wait request', { timeout: 5000 }, async () => {
  const services = createGuestOperations()
  const id = await services.dispatch('start', [{
    operation: 'process.spawn', program: process.execPath, args: ['-e', 'setInterval(() => {}, 1000)'],
  }])
  assert.equal(await services.dispatch('wait', []), id)
  const length = await services.dispatch('length', [id])
  const response = JSON.parse(new TextDecoder().decode(await services.dispatch('read', [id, length])))
  assert.equal(response.ok, true)
  await services.dispatch('start', [{ operation: 'process.wait', handle: response.value.handle }])
  await services.close()
})

for (const [name, metadata] of [
  ['oversized', 'x'.repeat(1024 * 1024)],
  ['unserializable', 1n],
]) {
  test(`${name} responses close their resource and deliver an error`, async () => {
    const closed = []
    const services = createGuestOperations({
      async dispatch (request) {
        if (request.operation === 'resource.close') closed.push(request.handle)
        else return { handle: 7, metadata }
      },
      async close () {},
    })
    try {
      const id = await services.dispatch('start', [{ operation: 'network.request' }])
      assert.equal(await services.dispatch('wait', []), id)
      const length = await services.dispatch('length', [id])
      const bytes = await services.dispatch('read', [id, length])
      const response = JSON.parse(new TextDecoder().decode(bytes))
      assert.equal(response.ok, false)
      assert.equal(typeof response.error.message, 'string')
      assert.deepEqual(closed, [7])
      await services.dispatch('cancel', [id])
      assert.deepEqual(closed, [7])
    } finally {
      await services.close()
    }
  })
}

test('failed cleanup of an oversized response still wakes the guest and surfaces at shutdown', async () => {
  const cleanupError = new Error('stream cancellation failed')
  const services = createGuestOperations({
    async dispatch (request) {
      if (request.operation === 'resource.close') throw cleanupError
      return { handle: 7, metadata: 'x'.repeat(1024 * 1024) }
    },
    async close () {},
  })
  const id = await services.dispatch('start', [{ operation: 'network.request' }])
  assert.equal(await services.dispatch('wait', []), id)
  const length = await services.dispatch('length', [id])
  const bytes = await services.dispatch('read', [id, length])
  assert.equal(JSON.parse(new TextDecoder().decode(bytes)).ok, false)
  await assert.rejects(services.close(), error => error instanceof AggregateError && error.errors.includes(cleanupError))
})

test('fetch timeout causes cross the guest boundary without exposing cause messages', async () => {
  for (const code of ['ETIMEDOUT', 'ESOCKETTIMEDOUT', 'UND_ERR_CONNECT_TIMEOUT']) {
    const services = createGuestOperations({
      async dispatch () {
        const cause = Object.assign(new Error('connection to https://user:secret@example.test failed'), { code })
        throw new TypeError('fetch failed', { cause })
      },
      async close () {},
    })
    try {
      const id = await services.dispatch('start', [{ operation: 'network.request' }])
      assert.equal(await services.dispatch('wait', []), id)
      const length = await services.dispatch('length', [id])
      const bytes = await services.dispatch('read', [id, length])
      assert.deepEqual(JSON.parse(new TextDecoder().decode(bytes)), {
        ok: false, error: { message: 'fetch failed', code },
      })
    } finally {
      await services.close()
    }
  }
})

test('a failed resource close returns a nonzero status through a live worker', async () => {
  const services = createGuestOperations({
    async dispatch (request) {
      if (request.operation === 'resource.close' && request.handle === 99) throw new Error('Invalid resource handle: 99')
    },
    async close () {},
  })
  const importsUrl = new URL('./guest-imports.mjs', import.meta.url).href
  const source = `
    const { parentPort } = require('node:worker_threads');
    (async () => {
      const { createGuestImports } = await import(${JSON.stringify(importsUrl)});
      const imports = createGuestImports(new WebAssembly.Memory({ initial: 1 }), message => parentPort.postMessage(message));
      parentPort.postMessage({ result: { failed: imports.resource_close(99), closed: imports.resource_close(1) } });
    })();
  `
  const worker = new Worker(source, { eval: true })
  services.attach(worker)
  try {
    const result = await new Promise((resolve, reject) => {
      worker.on('error', reject)
      worker.on('message', message => { if (message.result) resolve(message.result) })
    })
    assert.deepEqual(result, { failed: -1, closed: 0 })
  } finally {
    await worker.terminate()
    await services.close()
  }
})

test('a failed cleanup during cancellation surfaces at shutdown', async () => {
  const cleanupError = new Error('stream cancellation failed')
  const services = createGuestOperations({
    async dispatch (request) {
      if (request.operation === 'resource.close') throw cleanupError
      return { handle: 7 }
    },
    async close () {},
  })
  const id = await services.dispatch('start', [{ operation: 'network.request' }])
  assert.equal(await services.dispatch('wait', []), id)
  assert.equal(await services.dispatch('cancel', [id]), 0)
  await assert.rejects(services.close(), error => error instanceof AggregateError && error.errors.includes(cleanupError))
})

test('Uint8Array responses serialize across empty, top-level, nested, and shared structures', async () => {
  const shared = { bytes: Uint8Array.of(1, 2) }
  const timestamp = new Date('2026-01-01T00:00:00.000Z')
  const cases = [
    { input: new Uint8Array(), expected: [] },
    { input: Uint8Array.of(10, 20, 30), expected: [10, 20, 30] },
    {
      input: {
        empty: new Uint8Array(),
        nested: { first: shared, second: shared, items: [new Uint8Array(), Uint8Array.of(255)] },
        buffer: Buffer.from([7, 8]),
        timestamp,
        custom: { toJSON (key) { return { key, bytes: Uint8Array.of(3, 4) } } },
        label: 'ok',
      },
      expected: {
        empty: [],
        nested: { first: { bytes: [1, 2] }, second: { bytes: [1, 2] }, items: [[], [255]] },
        buffer: { type: 'Buffer', data: [7, 8] },
        timestamp: '2026-01-01T00:00:00.000Z',
        custom: { key: 'custom', bytes: [3, 4] },
        label: 'ok',
      },
    },
  ]
  for (const { input, expected } of cases) {
    const services = createGuestOperations({
      async dispatch () { return input },
      async close () {},
    })
    try {
      const id = await services.dispatch('start', [{ operation: 'custom.bytes' }])
      assert.equal(await services.dispatch('wait', []), id)
      const length = await services.dispatch('length', [id])
      const response = JSON.parse(new TextDecoder().decode(await services.dispatch('read', [id, length])))
      assert.deepEqual(response, { ok: true, value: expected })
    } finally {
      await services.close()
    }
  }
})

test('circular responses close their resource and deliver an error', async () => {
  const closed = []
  const services = createGuestOperations({
    async dispatch (request) {
      if (request.operation === 'resource.close') closed.push(request.handle)
      else {
        const circular = { handle: 9 }
        circular.self = circular
        return circular
      }
    },
    async close () {},
  })
  try {
    const id = await services.dispatch('start', [{ operation: 'network.request' }])
    assert.equal(await services.dispatch('wait', []), id)
    const length = await services.dispatch('length', [id])
    const response = JSON.parse(new TextDecoder().decode(await services.dispatch('read', [id, length])))
    assert.equal(response.ok, false)
    assert.match(response.error.message, /circular/i)
    assert.deepEqual(closed, [9])
  } finally {
    await services.close()
  }
})

test('getters are read once and primitive wrappers preserve their JSON unboxing', async () => {
  let plainReads = 0
  let binaryReads = 0
  let arrayReads = 0
  let toJsonGetterReads = 0
  const services = createGuestOperations({
    async dispatch (request) {
      if (request.operation === 'getters-plain') {
        return { get count () { return ++plainReads }, label: 'ok' }
      }
      if (request.operation === 'getters-binary') {
        return { get count () { return ++binaryReads }, bytes: Uint8Array.of(5, 6) }
      }
      if (request.operation === 'getters-mutate') {
        return { a: 1, get b () { this.a = 2; return 0 } }
      }
      if (request.operation === 'getters-array') {
        const list = [Uint8Array.of(1)]
        Object.defineProperty(list, 1, { enumerable: true, get () { return ++arrayReads } })
        return list
      }
      if (request.operation === 'tojson-self-ref') {
        return { toJSON (key) { return key === 'value' ? { again: this } : 1 } }
      }
      if (request.operation === 'tojson-nested') {
        return { toJSON () { return { label: 'keep', bytes: Uint8Array.of(1, 2), toJSON () { return 'drop' } } } }
      }
      if (request.operation === 'tojson-getter') {
        return { get toJSON () { toJsonGetterReads++; return () => ({ bytes: Uint8Array.of(9) }) } }
      }
      if (request.operation === 'custom-array-methods') {
        const list = [Uint8Array.of(1), Uint8Array.of(2)]
        list.slice = null
        list.push = null
        return list
      }
      if (request.operation === 'proxy-object') {
        return new Proxy({ bytes: Uint8Array.of(1), count: 1 }, {
          get (target, property, receiver) {
            return property === 'count' ? 2 : Reflect.get(target, property, receiver)
          },
        })
      }
      if (request.operation === 'proxy-array') {
        return new Proxy([Uint8Array.of(1), 1], {
          get (target, property, receiver) {
            return property === '1' ? 2 : Reflect.get(target, property, receiver)
          },
        })
      }
      if (request.operation === 'proxy-prototype') {
        const result = Object.create(new Proxy({}, {
          getOwnPropertyDescriptor () { throw new Error('prototype descriptor trap') },
        }))
        result.count = 1
        return result
      }
      if (request.operation === 'own-proto') {
        return Object.assign(JSON.parse('{"__proto__":{"keep":1}}'), { bytes: Uint8Array.of(1) })
      }
      // eslint-disable-next-line no-new-wrappers -- Verify JSON unboxing semantics for boxed primitives with extra properties.
      return { num: Object.assign(new Number(7), { bytes: Uint8Array.of(1) }), str: Object.assign(new String('hi'), { bytes: Uint8Array.of(2) }), bool: Object.assign(new Boolean(true), { bytes: Uint8Array.of(3) }) }
    },
    async close () {},
  })
  try {
    for (const [operation, expected] of [
      ['getters-plain', { ok: true, value: { count: 1, label: 'ok' } }],
      ['getters-binary', { ok: true, value: { count: 1, bytes: [5, 6] } }],
      ['getters-mutate', { ok: true, value: { a: 1, b: 0 } }],
      ['getters-array', { ok: true, value: [[1], 1] }],
      ['tojson-self-ref', { ok: true, value: { again: 1 } }],
      ['tojson-nested', { ok: true, value: { label: 'keep', bytes: [1, 2] } }],
      ['tojson-getter', { ok: true, value: { bytes: [9] } }],
      ['custom-array-methods', { ok: true, value: [[1], [2]] }],
      ['proxy-object', { ok: true, value: { bytes: [1], count: 2 } }],
      ['proxy-array', { ok: true, value: [[1], 2] }],
      ['proxy-prototype', { ok: true, value: { count: 1 } }],
      ['own-proto', JSON.parse('{"ok":true,"value":{"__proto__":{"keep":1},"bytes":[1]}}')],
      ['wrappers', { ok: true, value: { num: 7, str: 'hi', bool: true } }],
    ]) {
      const id = await services.dispatch('start', [{ operation }])
      assert.equal(await services.dispatch('wait', []), id)
      const length = await services.dispatch('length', [id])
      const response = JSON.parse(new TextDecoder().decode(await services.dispatch('read', [id, length])))
      assert.deepEqual(response, expected)
    }
    assert.equal(plainReads, 1)
    assert.equal(binaryReads, 1)
    assert.equal(arrayReads, 1)
    assert.equal(toJsonGetterReads, 1)
  } finally {
    await services.close()
  }
})
