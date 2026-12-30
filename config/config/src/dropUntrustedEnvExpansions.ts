import fs from 'fs'
import util from 'util'
import { envReplace } from '@pnpm/config.env-replace'

const AUTH_VALUE_KEYS = ['_authToken', '_auth', '_password', 'username', 'tokenHelper', 'cert', 'key'] as const
const AUTH_VALUE_KEY_SUFFIXES = AUTH_VALUE_KEYS.map(key => `:${key}`)

interface NpmConfig {
  sources: Record<string, { path?: string, data?: Record<string, unknown> } | undefined>
  parse: (contents: string, filePath: string, type: 'ini') => Record<string, unknown>
}

/** Repository settings must not expand environment variables into request destinations or credentials. */
export function dropUntrustedEnvExpansions (
  npmConfig: NpmConfig,
  name: 'project' | 'workspace',
  warnings: string[]
): void {
  const entry = npmConfig.sources[name]
  if (entry?.path == null || entry.data == null) return
  const { path: filePath, data: source } = entry
  let raw: Record<string, unknown>
  try {
    // BOM handling and section syntax must match the parser that populated this source.
    raw = npmConfig.parse(fs.readFileSync(filePath, 'utf8'), filePath, 'ini')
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
    if (typeof rawValue !== 'string' || !Object.hasOwn(source, expandedKey)) continue
    const isDestination = isRequestDestinationValueKey(expandedKey)
    if (!isDestination && !isAuthValueKey(expandedKey)) continue
    if (!expandsEnvVar(rawValue, source[expandedKey])) continue

    delete source[expandedKey]
    if (isDestination) {
      warnIgnoredRequestDestinationEnv(filePath, expandedKey, warnings)
    } else {
      warnIgnoredAuthValueEnv(filePath, expandedKey, warnings)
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

const EMPTY_ENV: NodeJS.ProcessEnv = Object.create(null)

/** Compare npm-conf's result with the same value expanded without access to the environment. */
function expandsEnvVar (rawValue: string, loadedValue: unknown): boolean {
  if (typeof loadedValue !== 'string') return false
  const trimmed = rawValue.trim()
  // npm-conf decodes double-quoted strings once more after INI parsing.
  const decoded = /^".*"$/.test(trimmed) ? JSON.parse(trimmed) as string : trimmed
  try {
    return loadedValue !== envReplace(decoded, EMPTY_ENV)
  } catch {
    // A placeholder without a fallback cannot resolve in an empty environment.
    return true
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
