import { createVerify } from 'node:crypto'

import { NPM_SIGNING_KEYS } from './npmSigningKeys.js'

export interface SigningKey {
  keyid: string
  key: string
  expires: string | null
}

export interface PackageSignature {
  keyid: string
  sig: string
}

/**
 * Checks the registry's signature over a package's identity and checksum.
 *
 * The registry serves both the tarball and the checksum, so a checksum taken
 * from it proves nothing on its own. This is what makes it worth anything: the
 * signature is made with a key the registry publishes but the download host
 * cannot mint, and the trusted copy of that key ships inside this package.
 *
 * Accepts the package if any of its signatures from a pinned, unexpired key
 * verifies.
 *
 * @throws if the package is unsigned, signed only with keys that aren't
 * pinned, or none of its pinned signatures verifies.
 */
export function verifyRegistrySignature (
  opts: {
    name: string
    version: string
    integrity: string
    signatures?: PackageSignature[]
    keys?: readonly SigningKey[]
    now?: Date
  }
): void {
  const pkg = `${opts.name}@${opts.version}`
  const signatures = opts.signatures ?? []
  if (signatures.length === 0) {
    throw new Error(`${pkg} carries no npm registry signature, so it cannot be verified.`)
  }

  // A package can carry several signatures, in no guaranteed order. Across a
  // rotation one can be from a key this installer does not pin, or from a
  // pinned key that has expired. Any pinned signature that verifies is enough.
  const keys = opts.keys ?? NPM_SIGNING_KEYS
  const candidates = signatures.flatMap((signature) => {
    const key = keys.find(({ keyid }) => keyid === signature.keyid)
    return key == null ? [] : [{ signature, key }]
  })
  if (candidates.length === 0) {
    throw new Error(`${pkg} is signed with an unexpected npm key (${signatures.map(({ keyid }) => keyid).join(', ')}).

If npm has rotated its signing key, this installer needs updating.
Until then, install pnpm another way: https://pnpm.io/installation`)
  }
  // Registry signatures cover the package identity and its content hash.
  const message = `${pkg}:${opts.integrity}`
  const now = (opts.now ?? new Date()).getTime()
  let firstFailure: string | undefined
  for (const { signature, key } of candidates) {
    const failure = checkSignature({ pkg, message, signature, key, now })
    if (failure == null) return
    firstFailure ??= failure
  }
  throw new Error(firstFailure)
}

/**
 * @returns why the signature does not prove the message, or `undefined` if it does.
 */
function checkSignature (
  opts: { pkg: string, message: string, signature: PackageSignature, key: SigningKey, now: number }
): string | undefined {
  const { pkg, key } = opts
  if (key.expires != null) {
    const expires = new Date(key.expires).getTime()
    // An unreadable date must not read as "never expires".
    if (Number.isNaN(expires)) {
      return `${pkg} is signed with an npm key whose expiry date cannot be read (${key.expires}).`
    }
    if (expires < opts.now) {
      return `${pkg} is signed with an npm key that expired on ${key.expires}.`
    }
  }
  // The signature list comes from the registry; a malformed entry must not abort the other candidates.
  if (typeof opts.signature.sig !== 'string') {
    return `The npm registry signature for ${pkg} is not valid. Refusing to install.`
  }
  const publicKey = `-----BEGIN PUBLIC KEY-----\n${key.key}\n-----END PUBLIC KEY-----`
  if (!createVerify('SHA256').update(opts.message).verify(publicKey, opts.signature.sig, 'base64')) {
    return `The npm registry signature for ${pkg} is not valid. Refusing to install.`
  }
  return undefined
}
