import { createStream } from './resources.mjs'

const maxTimeoutMs = 0x7fffffff

export async function request (resources, options, signal) {
  let url
  try {
    url = new URL(options.url)
  } catch {
    throw new TypeError('Invalid HTTP request URL')
  }
  if (url.username || url.password) throw new TypeError('HTTP URL credentials must be supplied as an Authorization header')
  if (url.protocol !== 'http:' && url.protocol !== 'https:') {
    throw new Error(`Unsupported HTTP protocol: ${url.protocol}`)
  }
  const controller = new AbortController()
  const timeoutMs = options.timeoutMs ?? 60000
  if (!isValidTimeout(timeoutMs)) throw new RangeError('Invalid HTTP timeout')
  if (options.totalTimeoutMs != null && !isValidTimeout(options.totalTimeoutMs)) {
    throw new RangeError('Invalid HTTP total timeout')
  }
  const totalTimer = options.totalTimeoutMs == null ? null
    : setTimeout(() => controller.abort(new Error('HTTP request deadline timed out')), options.totalTimeoutMs)
  const timer = setTimeout(() => controller.abort(new Error('HTTP request timed out')), timeoutMs)
  const pending = resources.add({ kind: 'request', close: () => controller.abort() })
  try {
    const body = options.bodyHandle == null ? options.binary : resources.get(options.bodyHandle, 'upload').readable
    const response = await fetch(url, {
      method: options.method ?? 'GET',
      headers: options.headers,
      body,
      ...(options.bodyHandle == null ? {} : { duplex: 'half' }),
      redirect: 'manual',
      signal: signal ? AbortSignal.any([controller.signal, signal]) : controller.signal,
    })
    const reader = response.body?.getReader()
    const streamReader = createStreamReader(reader, { controller, timeoutMs, totalTimer })
    const stream = createStream(streamReader.read, streamReader.close)
    signal?.throwIfAborted()
    return {
      handle: resources.add(stream),
      status: response.status,
      headers: decodedHeaders(response),
      url: response.url,
    }
  } catch (error) {
    clearTimeout(totalTimer)
    controller.abort()
    throw error
  } finally {
    clearTimeout(timer)
    resources.remove(pending)
  }
}

/**
 * Fetch decodes a gzip, deflate, or br body, so the encoded length and coding
 * no longer describe the bytes the guest reads. A response without a body,
 * such as one to HEAD or a 204 or 304, was not decoded and keeps both headers.
 */
function decodedHeaders ({ body, headers }) {
  const decoded = body != null && headers.get('content-encoding')?.split(',')
    .every(encoding => ['gzip', 'deflate', 'br'].includes(encoding.trim().toLowerCase()))
  return [...headers].filter(([name]) => !decoded || (name !== 'content-encoding' && name !== 'content-length'))
}

function createStreamReader (reader, { controller, timeoutMs, totalTimer }) {
  let readTimer = null
  let readDeadline = 0
  let reading = false

  function clearTimers () {
    clearTimeout(totalTimer)
    if (readTimer === null) return
    clearTimeout(readTimer)
    readTimer = null
  }

  function onReadTimeout () {
    readTimer = null
    if (!reading) return
    const remaining = readDeadline - performance.now()
    if (remaining > 0) {
      readTimer = setTimeout(onReadTimeout, Math.ceil(remaining))
      return
    }
    controller.abort(new Error('HTTP response timed out'))
  }

  async function read () {
    if (!reader) {
      clearTimers()
      return { done: true }
    }
    reading = true
    readDeadline = performance.now() + timeoutMs
    if (readTimer === null) readTimer = setTimeout(onReadTimeout, timeoutMs)
    else readTimer.ref?.()
    try {
      const chunk = await reader.read()
      if (chunk.done) clearTimers()
      return chunk
    } catch (error) {
      clearTimers()
      throw error
    } finally {
      reading = false
      readTimer?.unref?.()
    }
  }

  return { read, close () { clearTimers(); controller.abort() } }
}

function isValidTimeout (value) {
  return Number.isInteger(value) && value >= 1 && value <= maxTimeoutMs
}
