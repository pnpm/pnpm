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
