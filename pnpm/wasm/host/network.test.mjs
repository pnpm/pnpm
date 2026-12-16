import assert from 'node:assert/strict'
import { once } from 'node:events'
import { createServer } from 'node:http'
import { after, before, test } from 'node:test'
import { gzipSync } from 'node:zlib'

import { request } from './network.mjs'
import { createResources } from './resources.mjs'

const encodedBody = gzipSync('decoded body')
let server
let baseUrl

before(async () => {
  server = createServer((req, res) => {
    const status = req.url === '/no-content' ? 204 : 200
    res.writeHead(status, {
      'content-encoding': 'gzip',
      ...(status === 204 ? {} : { 'content-length': String(encodedBody.length) }),
    })
    res.end(req.method === 'HEAD' || status === 204 ? undefined : encodedBody)
  })
  server.listen(0, '127.0.0.1')
  await once(server, 'listening')
  baseUrl = `http://127.0.0.1:${server.address().port}`
})

after(() => server.close())

test('a decoded body drops the encoded length and coding', async () => {
  const headers = await requestHeaders({ url: `${baseUrl}/` })
  assert.equal(headers.has('content-encoding'), false)
  assert.equal(headers.has('content-length'), false)
})

test('a HEAD response keeps the server length and coding', async () => {
  const headers = await requestHeaders({ url: `${baseUrl}/`, method: 'HEAD' })
  assert.equal(headers.get('content-encoding'), 'gzip')
  assert.equal(headers.get('content-length'), String(encodedBody.length))
})

test('a 204 response keeps the server coding', async () => {
  const headers = await requestHeaders({ url: `${baseUrl}/no-content` })
  assert.equal(headers.get('content-encoding'), 'gzip')
})

async function requestHeaders (options) {
  const resources = createResources()
  const response = await request(resources, options)
  await resources.closeAll()
  return new Map(response.headers)
}

test('multi-chunk responses complete when chunks stay within timeoutMs across a longer total transfer', async t => {
  const localServer = createServer((_req, res) => {
    res.writeHead(200)
    let count = 0
    const interval = setInterval(() => {
      res.write(`chunk-${count++};`)
      if (count === 4) {
        clearInterval(interval)
        res.end()
      }
    }, 35)
    res.once('close', () => clearInterval(interval))
  })
  localServer.listen(0, '127.0.0.1')
  await once(localServer, 'listening')
  t.after(() => localServer.close())

  const resources = createResources()
  t.after(() => resources.closeAll())
  const response = await request(resources, {
    url: `http://127.0.0.1:${localServer.address().port}/`,
    timeoutMs: 80,
    totalTimeoutMs: 1000,
  })

  const stream = resources.get(response.handle, 'stream')
  const chunks = []
  while (true) {
    // eslint-disable-next-line no-await-in-loop -- Consume stream chunks sequentially.
    const { bytes, done } = await stream.read(65536)
    if (done) break
    chunks.push(Buffer.from(bytes))
  }
  assert.equal(Buffer.concat(chunks).toString(), 'chunk-0;chunk-1;chunk-2;chunk-3;')
})

test('stream reader keeps one timer across chunks and schedules remaining time on reschedule', async t => {
  let now = 1000
  t.mock.method(performance, 'now', () => now)
  const scheduled = []
  const cleared = []
  let nextTimerId = 1
  t.mock.method(globalThis, 'setTimeout', (callback, delay) => {
    const timer = { id: nextTimerId++, callback, delay, ref () {}, unref () {} }
    scheduled.push(timer)
    return timer
  })
  t.mock.method(globalThis, 'clearTimeout', timer => {
    if (timer) cleared.push(timer.id)
  })
  let controller
  const body = new ReadableStream({ start (value) { controller = value } })
  t.mock.method(globalThis, 'fetch', async () => new Response(body, { status: 200 }))

  const resources = createResources()
  t.after(() => resources.closeAll())
  const response = await request(resources, { url: 'http://127.0.0.1/stream', timeoutMs: 100 })
  // Header timer is scheduled during fetch and cleared on response arrival.
  assert.equal(scheduled.length, 1)
  assert.deepEqual(cleared, [1])

  const stream = resources.get(response.handle, 'stream')
  for (let index = 0; index < 20; index++) {
    now += 5
    controller.enqueue(Uint8Array.of(index))
    // eslint-disable-next-line no-await-in-loop -- Consume stream chunks sequentially under controlled clock.
    const chunk = await stream.read(65536)
    assert.deepEqual(chunk, { bytes: Uint8Array.of(index), done: false })
  }
  // All 20 reads shared the single read timer created on the first read.
  assert.equal(scheduled.length, 2)
  assert.equal(scheduled[1].delay, 100)

  // Advance after starting a read so the timer callback observes remaining time and reschedules deterministically.
  const pendingRead = stream.read(65536)
  now += 50
  scheduled[1].callback()
  assert.equal(scheduled.length, 3)
  assert.equal(scheduled[2].delay, 50)
  controller.enqueue(Uint8Array.of(99))
  assert.deepEqual(await pendingRead, { bytes: Uint8Array.of(99), done: false })

  controller.close()
  assert.deepEqual(await stream.read(65536), { bytes: new Uint8Array(), done: true })
  assert.ok(cleared.includes(scheduled[2].id))
})

test('HTTP timeouts exceeding Node 32-bit timer range are rejected', async t => {
  const resources = createResources()
  t.after(() => resources.closeAll())
  await assert.rejects(request(resources, { url: 'http://127.0.0.1/', timeoutMs: 0x80000000 }), RangeError)
  await assert.rejects(request(resources, { url: 'http://127.0.0.1/', totalTimeoutMs: 0x80000000 }), RangeError)
})

test('multi-chunk response stalls after the first chunk and times out', async t => {
  const localServer = createServer((_req, res) => {
    res.writeHead(200)
    res.write('first')
  })
  localServer.listen(0, '127.0.0.1')
  await once(localServer, 'listening')
  t.after(() => {
    localServer.closeAllConnections()
    localServer.close()
  })

  const resources = createResources()
  t.after(() => resources.closeAll())
  const response = await request(resources, {
    url: `http://127.0.0.1:${localServer.address().port}/`,
    timeoutMs: 60,
  })
  const stream = resources.get(response.handle, 'stream')
  const first = await stream.read(65536)
  assert.equal(first.done, false)
  assert.equal(Buffer.from(first.bytes).toString(), 'first')
  await assert.rejects(stream.read(65536), /HTTP response timed out/)
})

test('idle pauses between stream reads longer than timeoutMs do not abort the stream', async t => {
  let sendSecond
  const localServer = createServer((_req, res) => {
    res.writeHead(200)
    res.write('one')
    sendSecond = () => {
      res.write('two')
      res.end()
    }
  })
  localServer.listen(0, '127.0.0.1')
  await once(localServer, 'listening')
  t.after(() => {
    localServer.closeAllConnections()
    localServer.close()
  })

  const resources = createResources()
  t.after(() => resources.closeAll())
  const response = await request(resources, {
    url: `http://127.0.0.1:${localServer.address().port}/`,
    timeoutMs: 50,
  })
  const stream = resources.get(response.handle, 'stream')
  const first = await stream.read(65536)
  assert.equal(Buffer.from(first.bytes).toString(), 'one')
  await new Promise(resolve => setTimeout(resolve, 80))
  setTimeout(() => sendSecond(), 10)
  const second = await stream.read(65536)
  assert.equal(Buffer.from(second.bytes).toString(), 'two')
  const end = await stream.read(65536)
  assert.equal(end.done, true)
})
