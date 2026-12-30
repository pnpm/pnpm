/** The longest value Windows allows in an environment variable. */
const MAX_WINDOWS_ENV_LENGTH = 32_767
const MAX_WINDOWS_ENV_EXPANSIONS = 32

/** A directory that is empty before or after expansion leaves the next fallback in effect. */
export function dirFromEnv (name: string, env: NodeJS.ProcessEnv, expandWindows: boolean): string | undefined {
  const value = env[name]
  if (!value) return undefined
  return expandWindows ? expandWindowsEnv(name, value, env) || undefined : value
}

/**
 * Expands the `%NAME%` references Windows leaves in a value it did not expand
 * itself, as pnpm does before using the value as a directory.
 *
 * @throws if a reference names no variable, as pnpm does.
 */
function expandWindowsEnv (name: string, value: string, env: NodeJS.ProcessEnv): string {
  const lookup = windowsEnvLookup(env)
  const seen = new Set<string>()
  let current = value
  // Bounded, because a variable can reference itself, even twice over.
  while (firstWindowsPercentVar(current) != null) {
    if (seen.has(current) || seen.size === MAX_WINDOWS_ENV_EXPANSIONS) break
    seen.add(current)
    const next = substituteWindowsPercentVarsOnce(current, lookup)
    if (next == null) break
    current = next
  }
  return checkWindowsUnresolved(name, current)
}

function checkWindowsUnresolved (name: string, value: string): string {
  const unexpanded = firstWindowsPercentVar(value)
  if (unexpanded == null) return value
  throw new Error(`${name} contains an unexpanded environment variable: ${unexpanded}`)
}

function windowsEnvLookup (env: NodeJS.ProcessEnv): (varName: string) => string | undefined {
  const keys = new Map<string, string>()
  for (const key of Object.keys(env)) {
    const upper = key.toUpperCase()
    if (!keys.has(upper)) keys.set(upper, key)
  }
  return (varName) => {
    const key = keys.get(varName.toUpperCase())
    return key == null ? undefined : env[key]
  }
}

function substituteWindowsPercentVarsOnce (
  value: string,
  lookup: (varName: string) => string | undefined
): string | undefined {
  let state: WindowsPercentState = { next: '', changed: false, rest: value }
  while (state.rest !== '') {
    state = advanceWindowsPercent(state, lookup)
    if (state.next.length > MAX_WINDOWS_ENV_LENGTH) return undefined
  }
  return state.changed && state.next.length <= MAX_WINDOWS_ENV_LENGTH ? state.next : undefined
}

interface WindowsPercentState {
  next: string
  changed: boolean
  rest: string
}

function advanceWindowsPercent (
  state: WindowsPercentState,
  lookup: (varName: string) => string | undefined
): WindowsPercentState {
  const start = state.rest.indexOf('%')
  if (start === -1) return { next: state.next + state.rest, changed: state.changed, rest: '' }
  const prefix = state.next + state.rest.slice(0, start)
  const after = state.rest.slice(start + 1)
  const end = after.indexOf('%')
  if (end === -1) return { next: prefix + state.rest.slice(start), changed: state.changed, rest: '' }
  const name = after.slice(0, end)
  if (!isWindowsEnvName(name)) return { next: prefix + '%', changed: state.changed, rest: after }
  const replacement = lookup(name)
  return {
    next: prefix + (replacement ?? `%${name}%`),
    changed: state.changed || replacement != null,
    rest: after.slice(end + 1),
  }
}

function firstWindowsPercentVar (value: string): string | undefined {
  let rest = value
  while (true) {
    const start = rest.indexOf('%')
    if (start === -1) return undefined
    const after = rest.slice(start + 1)
    const end = after.indexOf('%')
    if (end === -1) return undefined
    const name = after.slice(0, end)
    if (isWindowsEnvName(name)) return `%${name}%`
    rest = after
  }
}

function isWindowsEnvName (name: string): boolean {
  return name.length > 0 &&
    !name.startsWith(' ') &&
    !name.endsWith(' ') &&
    /^[\w.() -]*$/.test(name)
}
