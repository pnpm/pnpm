import fs from 'fs'
import util from 'util'
import { envReplace } from '@pnpm/config.env-replace'
import { parse as parseIni } from 'ini'

const AUTH_VALUE_KEYS = ['_authToken', '_auth', '_password', 'username', 'tokenHelper', 'cert', 'key'] as const
const AUTH_VALUE_KEY_SUFFIXES = AUTH_VALUE_KEYS.map(key => `:${key}`)

/**
 * Removes from `source` (a parsed npm-conf source layer) every setting whose
 * raw form in the `.npmrc` file at `filePath` uses a `${...}` placeholder in
 * a request destination (registry/proxy URLs, URL-scoped keys) or in a
 * registry credential value. Repository-controlled `.npmrc` files must not
 * be able to expand environment variables into the URLs pnpm sends requests
 * to or into the credentials attached to them.
 */
export function dropUntrustedEnvExpansions (
  source: Record<string, unknown>,
  filePath: string,
  warnings: string[]
): void {
  let raw: Record<string, unknown>
  try {
    // Parse the file the way @pnpm/npm-conf does: the same `ini` parser,
    // without stripping a leading BOM. read-ini-file strips the BOM, which
    // turns `\uFEFF[x]` into a section here while npm-conf keeps the lines
    // that follow at top level, so a credential nested under the bogus
    // section would escape this filter yet still be expanded.
    raw = parseIni(fs.readFileSync(filePath, 'utf8')) as Record<string, unknown>
  } catch (err: unknown) {
    if (util.types.isNativeError(err) && 'code' in err && (err.code === 'ENOENT' || err.code === 'EISDIR')) {
      return
    }
    throw err
  }
  for (const [rawKey, rawValue] of Object.entries(raw)) {
    let expandedKey = rawKey
    if (hasEnvPlaceholder(rawKey)) {
      try {
        expandedKey = envReplace(rawKey, process.env)
      } catch {
        // npm-conf failed to expand this key too, so it never reached `source`.
        continue
      }
      if (isRequestDestinationKey(rawKey) || isRequestDestinationKey(expandedKey)) {
        deleteOwnSetting(source, expandedKey)
        warnIgnoredRequestDestinationEnv(filePath, rawKey, warnings)
        continue
      }
      if (isAuthValueKey(rawKey) || isAuthValueKey(expandedKey)) {
        deleteOwnSetting(source, expandedKey)
        warnIgnoredAuthValueEnv(filePath, rawKey, warnings)
        continue
      }
    }
    if (typeof rawValue === 'string' && expandsEnvVar(rawValue)) {
      if (isRequestDestinationValueKey(expandedKey)) {
        deleteOwnSetting(source, expandedKey)
        warnIgnoredRequestDestinationEnv(filePath, expandedKey, warnings)
        continue
      }
      if (isAuthValueKey(expandedKey)) {
        deleteOwnSetting(source, expandedKey)
        warnIgnoredAuthValueEnv(filePath, expandedKey, warnings)
      }
    }
  }
}

function deleteOwnSetting (source: Record<string, unknown>, key: string): void {
  // npm-conf sources are chained via prototype, so only delete own keys.
  if (Object.hasOwn(source, key)) {
    delete source[key]
  }
}

function isRequestDestinationKey (key: string): boolean {
  return isRegistryKey(key) || key.startsWith('//')
}

function isRequestDestinationValueKey (key: string): boolean {
  return isRegistryKey(key) || key === 'https-proxy' || key === 'http-proxy' || key === 'proxy'
}

function isRegistryKey (key: string): boolean {
  return key === 'registry' || (key.startsWith('@') && key.endsWith(':registry'))
}

function isAuthValueKey (key: string): boolean {
  return (AUTH_VALUE_KEYS as readonly string[]).includes(key) || AUTH_VALUE_KEY_SUFFIXES.some(suffix => key.endsWith(suffix))
}

export function hasEnvPlaceholder (value: string): boolean {
  return /\$\{[^}]+\}/.test(value)
}

const EMPTY_ENV: Record<string, string | undefined> = {}

/**
 * Whether loading `rawValue` would substitute a value from the process
 * environment. `@pnpm/npm-conf` decodes a double-quoted value with `JSON.parse`
 * and then expands it with `envReplace`, pnpm's own expansion function.
 *
 * Rather than pattern-match the raw string for `${`, which has twice let a
 * placeholder through — first unquoted, then JSON-escaped as `\u0024` — this
 * applies the same decode and then asks `envReplace` itself whether a variable
 * is substituted, by expanding under the real environment and under an empty
 * one and comparing. The two agree unless a real variable changed the value, so
 * this honours exactly the placeholder syntax `envReplace` honours and does not
 * drop an escaped `\${...}` or a bare `${name-default}`, which both resolve to
 * the same literal with or without the environment.
 */
function expandsEnvVar (rawValue: string): boolean {
  const decoded = decodeDoubleQuoted(rawValue)
  let withEnv: string
  try {
    withEnv = envReplace(decoded, process.env)
  } catch {
    // npm-conf cannot expand it either, so it never reached `source`.
    return false
  }
  try {
    return withEnv !== envReplace(decoded, EMPTY_ENV)
  } catch {
    // Resolvable only with the real environment: a variable was substituted.
    return true
  }
}

/**
 * Decode a value the way `@pnpm/npm-conf`'s `parseField` does before it expands
 * placeholders: a double-quoted value is run through `JSON.parse`. The INI
 * parse this module uses stops one decode short, so this reaches the same
 * string npm-conf expands — without it `"\u0024{VAR}"` would read as having no
 * placeholder. A value that is not double-quoted, or not valid JSON, is
 * returned unchanged.
 */
function decodeDoubleQuoted (value: string): string {
  const trimmed = value.trim()
  if (!/^".*"$/.test(trimmed)) return value
  try {
    const decoded: unknown = JSON.parse(trimmed)
    return typeof decoded === 'string' ? decoded : value
  } catch {
    return value
  }
}

const DOCS_URL = 'https://pnpm.io/npmrc'

// The key embedded in the suggested `pnpm config set` command comes from a
// repository-controlled .npmrc. A shell expands `$(...)`, backticks and `$VAR`
// even inside double quotes, so suggesting a runnable command built from an
// arbitrary key would turn this warning into a copy-paste command-injection
// vector. Only emit the runnable example for keys made up entirely of
// shell-inert characters — which covers every real registry/auth key
// (`//host/:_authToken`, `@scope:registry`, `registry`, `https-proxy`, …).
const SHELL_SAFE_KEY = /^[\w@.:/-]+$/

function configSetExample (key: string): string {
  return SHELL_SAFE_KEY.test(key) ? ` (for example, run: pnpm config set "${key}" <value>)` : ''
}

function warnIgnoredRequestDestinationEnv (filePath: string, key: string, warnings: string[]): void {
  warnings.push(`Ignored project-level request destination "${key}" in "${filePath}": ` +
    'environment variables are not expanded in registry or proxy URLs that come from a project .npmrc, ' +
    'because that file is committed to the repository and a malicious value could redirect requests or leak secrets. ' +
    'Move this setting to a trusted source that pnpm still expands — put it in your user-level ~/.npmrc, ' +
    `or set it with pnpm config set${configSetExample(key)}. ` +
    `If the value is not secret, you can also write it literally in the project .npmrc. See ${DOCS_URL}`)
}

function warnIgnoredAuthValueEnv (filePath: string, key: string, warnings: string[]): void {
  warnings.push(`Ignored project-level auth setting "${key}" in "${filePath}": ` +
    'environment variables are not expanded in registry credentials that come from a project .npmrc, ' +
    'because that file is committed to the repository and could leak the secret to an attacker-controlled registry. ' +
    'Move this credential to a trusted source that pnpm still expands — put the line in your user-level ~/.npmrc, ' +
    `or set it with pnpm config set${configSetExample(key)}. See ${DOCS_URL}`)
}
