import crypto from 'node:crypto'
import fs from 'node:fs'
import path from 'node:path'

import { fetchVerifiedNodeShasums } from '@pnpm/crypto.shasums-file'
import * as openpgp from 'openpgp'

import { COMPROMISED_NODE_RELEASE_KEYS } from '../src/compromisedNodeReleaseKeys.js'
import { NODE_RELEASE_KEYS } from '../src/nodeReleaseKeys.js'

const SHASUMS_URL = 'https://nodejs.example.test/download/release/v22.11.0/SHASUMS256.txt'
const SHASUMS = 'deadbeef'.repeat(8) + '  node-v22.11.0-darwin-arm64.tar.gz\n'

async function makeKey () {
  const { privateKey, publicKey } = await openpgp.generateKey({
    userIDs: [{ name: 'Test Node Releaser', email: 'test@nodejs.example' }],
    format: 'armored',
  })
  return { privateKey: await openpgp.readPrivateKey({ armoredKey: privateKey }), armoredKey: publicKey }
}

async function detachedSig (privateKey: openpgp.PrivateKey, content: string): Promise<Uint8Array> {
  const message = await openpgp.createMessage({ binary: new TextEncoder().encode(content) })
  return openpgp.sign({ message, signingKeys: privateKey, detached: true, format: 'binary' }) as Promise<Uint8Array>
}

function mockFetch (responses: Record<string, { ok: boolean, body?: Uint8Array }>) {
  return (async (url: string) => {
    const res = responses[url]
    if (!res) return { ok: false, status: 404 }
    return { ok: res.ok, status: res.ok ? 200 : 404, arrayBuffer: async () => res.body!.buffer }
  }) as never
}

test('returns the SHASUMS content when the detached signature verifies against a trusted key', async () => {
  const key = await makeKey()
  const fetch = mockFetch({
    [SHASUMS_URL]: { ok: true, body: new TextEncoder().encode(SHASUMS) },
    [`${SHASUMS_URL}.sig`]: { ok: true, body: await detachedSig(key.privateKey, SHASUMS) },
  })

  await expect(fetchVerifiedNodeShasums(fetch, SHASUMS_URL, [key])).resolves.toBe(SHASUMS)
})

test('throws when the signature was made by an untrusted key', async () => {
  const signer = await makeKey()
  const trusted = await makeKey()
  const fetch = mockFetch({
    [SHASUMS_URL]: { ok: true, body: new TextEncoder().encode(SHASUMS) },
    [`${SHASUMS_URL}.sig`]: { ok: true, body: await detachedSig(signer.privateKey, SHASUMS) },
  })

  await expect(fetchVerifiedNodeShasums(fetch, SHASUMS_URL, [trusted])).rejects.toThrow(/signature/i)
})

test('throws when the SHASUMS content was tampered with after signing', async () => {
  const key = await makeKey()
  const fetch = mockFetch({
    [SHASUMS_URL]: { ok: true, body: new TextEncoder().encode(SHASUMS.replace('deadbeef', 'tampered0')) },
    [`${SHASUMS_URL}.sig`]: { ok: true, body: await detachedSig(key.privateKey, SHASUMS) },
  })

  await expect(fetchVerifiedNodeShasums(fetch, SHASUMS_URL, [key])).rejects.toThrow(/signature/i)
})

test('throws when the signature file is missing', async () => {
  const key = await makeKey()
  const fetch = mockFetch({
    [SHASUMS_URL]: { ok: true, body: new TextEncoder().encode(SHASUMS) },
  })

  await expect(fetchVerifiedNodeShasums(fetch, SHASUMS_URL, [key])).rejects.toThrow(/SHASUMS256.txt.sig/)
})

test.each(NODE_RELEASE_KEYS)('the bundled key $fingerprint is readable and matches its fingerprint', async ({ fingerprint, armoredKey }) => {
  const key = await openpgp.readKey({ armoredKey })
  expect(key.getFingerprint().toUpperCase()).toBe(fingerprint)
})

test('a key with pinned digests is trusted only for the pinned files', async () => {
  const key = await makeKey()
  const pinnedKey = {
    armoredKey: key.armoredKey,
    pinnedDigests: [crypto.createHash('sha256').update(SHASUMS).digest('hex')],
  }
  const forged = SHASUMS.replace('deadbeef', 'f0f0f0f0')
  const fetchSigned = async (content: string) => mockFetch({
    [SHASUMS_URL]: { ok: true, body: new TextEncoder().encode(content) },
    [`${SHASUMS_URL}.sig`]: { ok: true, body: await detachedSig(key.privateKey, content) },
  })

  await expect(fetchVerifiedNodeShasums(await fetchSigned(SHASUMS), SHASUMS_URL, [pinnedKey])).resolves.toBe(SHASUMS)
  await expect(fetchVerifiedNodeShasums(await fetchSigned(forged), SHASUMS_URL, [pinnedKey])).rejects.toThrow(/signature/i)
})

function historicalRelease () {
  const fixtures = path.join(__dirname, 'fixtures/v22.22.0')
  const body = fs.readFileSync(path.join(fixtures, 'SHASUMS256.txt'))
  const fetch = mockFetch({
    [SHASUMS_URL]: { ok: true, body: new Uint8Array(body) },
    [`${SHASUMS_URL}.sig`]: { ok: true, body: new Uint8Array(fs.readFileSync(path.join(fixtures, 'SHASUMS256.txt.sig'))) },
  })

  return { body, fetch }
}

test('a release signed by a compromised key before it was revoked still verifies', async () => {
  const { body, fetch } = historicalRelease()
  await expect(fetchVerifiedNodeShasums(fetch, SHASUMS_URL)).resolves.toBe(body.toString('utf8'))
})

test('the bundled verifier rejects the same signed release without its pinned digest', async () => {
  const { body, fetch } = historicalRelease()
  const digest = crypto.createHash('sha256').update(body).digest('hex')
  await jest.isolateModulesAsync(async () => {
    const { COMPROMISED_NODE_RELEASE_KEYS: pins } = await import('../lib/compromisedNodeReleaseKeys.js')
    for (const [fingerprint, digests] of Object.entries(pins)) {
      jest.replaceProperty(pins, fingerprint, digests.filter(value => value !== digest))
    }
    const verifier = await import('@pnpm/crypto.shasums-file')
    await expect(verifier.fetchVerifiedNodeShasums(fetch, SHASUMS_URL)).rejects.toMatchObject({
      code: 'ERR_PNPM_NODE_SHASUMS_SIGNATURE_INVALID',
    })
  })
})

test('every compromised key is bundled', () => {
  const bundled = NODE_RELEASE_KEYS.map(({ fingerprint }) => fingerprint as string)
  expect(bundled).toEqual(expect.arrayContaining(Object.keys(COMPROMISED_NODE_RELEASE_KEYS)))
})
