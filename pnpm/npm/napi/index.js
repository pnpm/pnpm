'use strict'

// Loader for the pnpm-napi native addon.
//
// Resolution order:
// 1. PNPM_NAPI_BINARY env var — explicit path to a .node file (local dev,
//    custom builds).
// 2. A platform package (`@pnpm/napi.<platform>`) installed as an
//    optionalDependency (release-time; injected by the package generator like
//    the `@pnpm/exe.*` packages).
// 3. A locally built artifact next to this file or under the Cargo target dir
//    (development checkouts).

const path = require('node:path')
const fs = require('node:fs')
const os = require('node:os')

// `'glibc' | 'musl' | null` — `null` when the host isn't Linux or the libc
// can't be probed (`process.report` may be unavailable/disabled). glibc builds
// set `glibcVersionRuntime`; musl leaves it unset.
function detectLinuxLibc() {
  if (process.platform !== 'linux') return null
  try {
    return process.report?.getReport()?.header?.glibcVersionRuntime ? 'glibc' : 'musl'
  } catch {
    return null
  }
}

// Ordered platform triples to try. On Linux both libc variants are attempted
// (ordered by detection) so a musl host whose libc can't be probed still
// resolves the `-musl` addon instead of failing on the glibc one; elsewhere
// there is a single triple.
function platformTriples() {
  const { platform, arch } = process
  if (platform === 'linux') {
    const order = detectLinuxLibc() === 'musl' ? ['-musl', ''] : ['', '-musl']
    return order.map((suffix) => `linux-${arch}${suffix}`)
  }
  return [`${platform}-${arch}`]
}

// Must match TARGETS in scripts/generate-packages.mjs: hosts outside this set
// (the CLI-only linux-loong64 and netbsd-x64 among them) have no published
// platform package, so none is offered as a candidate.
const RELEASED_TRIPLES = new Set([
  'win32-x64',
  'win32-arm64',
  'darwin-x64',
  'darwin-arm64',
  'linux-x64',
  'linux-arm64',
  'linux-riscv64',
  'linux-ppc64',
  'linux-s390x',
  'linux-x64-musl',
  'linux-arm64-musl',
  'freebsd-x64',
  'android-arm64',
  'android-x64',
])

// Node reports both POWER endiannesses as `ppc64` and npm's `cpu` field cannot
// tell them apart, so a big-endian host can install the little-endian addon.
// Only the little-endian build is released, so no platform package can serve
// such a host and one built locally is all that is left.
function releasedPlatformTriples() {
  if (process.arch === 'ppc64' && os.endianness() !== 'LE') return []
  return platformTriples().filter((triple) => RELEASED_TRIPLES.has(triple))
}

function hasReleasedPlatformPackage() {
  return releasedPlatformTriples().length > 0
}

function tryLoad(candidate, loadErrors) {
  if (!candidate) return null
  try {
    if (candidate.endsWith('.node') && !fs.existsSync(candidate)) return null
    return require(candidate)
  } catch (err) {
    if (isRetryableLoadError(err, candidate)) {
      loadErrors.push(err)
      return null
    }
    throw err
  }
}

function isRetryableLoadError(err, candidate) {
  if (!err) return false
  // The candidate isn't installed (platform package absent) — try the next one.
  if (isMissingCandidate(err, candidate)) return true
  // The candidate exists but is the wrong libc / ABI: `require()` throws
  // `ERR_DLOPEN_FAILED`. Fall through to the other Linux libc variant rather
  // than aborting the whole load on a wrong first guess.
  return err.code === 'ERR_DLOPEN_FAILED'
}

function isMissingCandidate(err, candidate) {
  return (
    err &&
    err.code === 'MODULE_NOT_FOUND' &&
    typeof err.message === 'string' &&
    err.message.includes(`'${candidate}'`)
  )
}

function loadFailure(triple, loadErrors) {
  const remedy = hasReleasedPlatformPackage()
    ? 'Install the matching @pnpm/napi platform package, or point ' +
      'PNPM_NAPI_BINARY at a locally built .node file.'
    : 'No addon is published for this host, so point PNPM_NAPI_BINARY at a ' +
      'locally built .node file.'
  const error = new Error(`Failed to load the pnpm Rust engine for ${triple}. ${remedy}`)
  if (loadErrors.length > 0) {
    error.cause = loadErrors[0]
  }
  return error
}

function loadBinding() {
  const triples = platformTriples()
  const loadErrors = []
  // An explicit PNPM_NAPI_BINARY is strict: it must be a `.node` file (so a
  // non-.node value can't be require()'d as an arbitrary module), and if it
  // exists but fails to load we surface that error directly rather than
  // silently falling back to a platform package.
  const explicit = process.env.PNPM_NAPI_BINARY
  if (explicit) {
    if (!explicit.endsWith('.node')) {
      throw new Error(`PNPM_NAPI_BINARY must point to a .node addon file, got: ${explicit}`)
    }
    if (fs.existsSync(explicit)) {
      return require(explicit)
    }
    loadErrors.push(new Error(`PNPM_NAPI_BINARY was set but not found: ${explicit}`))
  }
  // Platform packages / local artifacts. On Linux both libc variants are tried,
  // so a wrong-ABI first candidate (an `ERR_DLOPEN_FAILED`) falls through to the
  // other rather than aborting.
  const released = new Set(releasedPlatformTriples())
  const candidates = [
    ...triples.flatMap((triple) => [
      ...(released.has(triple) ? [`@pnpm/napi.${triple}`] : []),
      path.join(__dirname, `pnpm-napi.${triple}.node`),
    ]),
    path.join(__dirname, 'pnpm-napi.node'),
  ]
  for (const candidate of candidates) {
    const binding = tryLoad(candidate, loadErrors)
    if (binding) return binding
  }
  throw loadFailure(triples[0], loadErrors)
}

// The Rust side encodes structured error fields (code/hint) as a JSON envelope
// in the thrown error's message, prefixed with PNPM_ERR_JSON:. Lift them back
// onto the Error object so consumers keep reading `err.code` / `err.hint`.
const ENVELOPE_PREFIX = 'PNPM_ERR_JSON:'
function decorateError(err) {
  if (err && typeof err.message === 'string' && err.message.startsWith(ENVELOPE_PREFIX)) {
    try {
      const parsed = JSON.parse(err.message.slice(ENVELOPE_PREFIX.length))
      if (parsed.code != null) err.code = parsed.code
      if (parsed.hint != null) err.hint = parsed.hint
      if (typeof parsed.message === 'string') err.message = parsed.message
    } catch {
      // Leave the error untouched if the envelope doesn't parse.
    }
  }
  return err
}

// Wrap every exported function so both sync throws and rejected promises get
// the envelope lifted. Non-function exports (if any) pass through unchanged.
function wrapExports(binding) {
  const wrapped = {}
  for (const key of Object.keys(binding)) {
    const value = binding[key]
    if (typeof value !== 'function') {
      wrapped[key] = value
      continue
    }
    wrapped[key] = function (...args) {
      try {
        const result = value.apply(this, args)
        if (result && typeof result.then === 'function') {
          return result.then(
            (resolved) => resolved,
            (err) => {
              throw decorateError(err)
            }
          )
        }
        return result
      } catch (err) {
        throw decorateError(err)
      }
    }
  }
  return wrapped
}

// The engine dispatches the readPackage hook through a threadsafe function,
// which costs roughly one event-loop tick per call — tens of thousands of
// per-manifest calls serialize a large resolution behind the JS event loop.
// Synthesize the batch form of the consumer's per-manifest hook so the native
// side can serve a whole batch per call. The extra argument is ignored by
// binaries that predate the batch contract, and a batch-aware binary falls
// back to per-manifest dispatch when the wrapper is older than it.
function withBatchedReadPackageHook(exports) {
  const nativeInstall = exports.install
  if (typeof nativeInstall !== 'function') return exports
  exports.install = function (options, onLog, readPackageHook, ...rest) {
    const batchHook = typeof readPackageHook === 'function'
      ? (manifests, resolvedDirs) => {
        // Guard against a binary that invokes the batch hook without the
        // dirs array (version skew): treat every entry as a non-directory
        // resolution rather than throwing.
        const dirs = Array.isArray(resolvedDirs) ? resolvedDirs : []
        return manifests.map((manifest, i) => {
          const transformed = readPackageHook(manifest, dirs[i] == null ? undefined : dirs[i])
          // The engine cannot await the hook: a returned promise would be
          // serialized as an empty manifest and silently corrupt resolution.
          if (transformed && typeof transformed.then === 'function') {
            throw new TypeError('readPackageHook must be synchronous and return the manifest, not a promise')
          }
          return transformed
        })
      }
      : undefined
    return nativeInstall.call(this, options, onLog, readPackageHook, batchHook, ...rest)
  }
  return exports
}

module.exports = withBatchedReadPackageHook(wrapExports(loadBinding()))
