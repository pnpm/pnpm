import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import process from 'node:process'
import { test } from 'node:test'
import { fileURLToPath } from 'node:url'

const loaderPath = path.resolve(fileURLToPath(import.meta.url), '../../index.js')

test('a big-endian POWER host is not offered the released addon', (t) => {
  const result = loadOn(t, { arch: 'ppc64', endianness: 'BE' })

  // Both POWER platform packages resolve in there, so loading one would have
  // succeeded. Failing is what proves neither was offered as a candidate.
  assert.match(result, /^FAILED /)
  assert.match(result, /No addon is published for this host/)
  assert.doesNotMatch(result, /@pnpm\/napi\./)
})

test('a little-endian POWER host is offered its platform package', (t) => {
  const result = loadOn(t, { arch: 'ppc64', endianness: 'LE' })

  assert.equal(result, 'LOADED linux-ppc64')
})

test('a host with no published addon is not offered a platform package', (t) => {
  for (const [platform, arch, triple] of [
    ['linux', 'loong64', 'linux-loong64'],
    ['netbsd', 'x64', 'netbsd-x64'],
  ]) {
    const result = loadOn(t, { platform, arch, endianness: 'LE', triple })

    // A fixture package resolves in there, so loading it would have succeeded.
    // Failing is what proves the unpublished package was never a candidate.
    assert.match(result, /^FAILED /)
    assert.match(result, /No addon is published for this host/)
    assert.doesNotMatch(result, /@pnpm\/napi\./)
  }
})

/**
 * Load the addon loader in a child process presenting itself as a glibc host
 * of the given platform (Linux by default), architecture, and byte order, from
 * a directory carrying a stand-in platform package for `triple` and its `-musl`
 * variant (the POWER triples by default). Offering one is therefore
 * observable: the load succeeds and names the package it came from.
 *
 * @param {import('node:test').TestContext} t The test, for cleanup.
 * @param {{ platform?: string, arch: string, endianness: 'LE' | 'BE', triple?: string }} host The host to present.
 * @returns {string} `LOADED <triple>`, or `FAILED <message>`.
 */
function loadOn (t, host) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'pnpm-napi-loader-'))
  t.after(() => { fs.rmSync(dir, { recursive: true, force: true }) })
  const loaderCopy = path.join(dir, 'index.js')
  fs.copyFileSync(loaderPath, loaderCopy)
  const triples = host.triple ? [host.triple, `${host.triple}-musl`] : ['linux-ppc64', 'linux-ppc64-musl']
  for (const triple of triples) {
    const packageDir = path.join(dir, 'node_modules', '@pnpm', `napi.${triple}`)
    fs.mkdirSync(packageDir, { recursive: true })
    fs.writeFileSync(
      path.join(packageDir, 'package.json'),
      JSON.stringify({ name: `@pnpm/napi.${triple}`, version: '0.0.0', main: 'index.js' })
    )
    fs.writeFileSync(path.join(packageDir, 'index.js'), `module.exports = { loadedFrom: ${JSON.stringify(triple)} }\n`)
  }

  // The libc is faked too, so the candidate order does not depend on the
  // platform this test itself runs on.
  const script = `
    const os = require('node:os')
    Object.defineProperty(process, 'platform', { value: ${JSON.stringify(host.platform ?? 'linux')}, configurable: true })
    Object.defineProperty(process, 'arch', { value: ${JSON.stringify(host.arch)}, configurable: true })
    Object.defineProperty(process, 'report', {
      value: { getReport: () => ({ header: { glibcVersionRuntime: '2.39' } }) },
      configurable: true,
    })
    Object.defineProperty(os, 'endianness', { value: () => ${JSON.stringify(host.endianness)}, configurable: true })
    try {
      process.stdout.write('LOADED ' + require(${JSON.stringify(loaderCopy)}).loadedFrom)
    } catch (err) {
      process.stdout.write('FAILED ' + err.message)
    }
  `
  const env = { ...process.env }
  delete env.PNPM_NAPI_BINARY
  return execFileSync(process.execPath, ['-e', script], { encoding: 'utf8', env })
}

test('loader candidates match the release target matrix', (t) => {
  const generatorPath = path.resolve(fileURLToPath(import.meta.url), '../../scripts/generate-packages.mjs')
  const generatorSource = fs.readFileSync(generatorPath, 'utf8')
  const targets = generatorSource
    .split('\n')
    .filter((line) => line.includes('packageTarget:'))
    .map((line) => {
      const match = line.match(/platform: '([^']+)', arch: '([^']+)'.*packageTarget: '([^']+)'/)
      assert.ok(match, `unrecognized target line: ${line}`)
      return { platform: match[1], arch: match[2], triple: match[3] }
    })
  assert.ok(targets.length > 0)

  const loaderSource = fs.readFileSync(loaderPath, 'utf8')
  const block = loaderSource.match(/const RELEASED_TRIPLES = new Set\(\[([\s\S]*?)\]\)/)
  assert.ok(block, 'RELEASED_TRIPLES block not found')
  const loaderTriples = [...block[1].matchAll(/'([^']+)'/g)].map((match) => match[1])
  assert.deepEqual(
    [...loaderTriples].sort(),
    targets.map(({ triple }) => triple).sort()
  )

  for (const { platform, arch, triple } of targets) {
    const result = loadOn(t, { platform, arch, endianness: 'LE', triple })
    assert.equal(result, `LOADED ${triple}`)
  }
})
