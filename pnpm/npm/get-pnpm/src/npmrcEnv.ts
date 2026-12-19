export interface ExpandedNpmrcEnv {
  /** The text with every resolved placeholder replaced. */
  value: string
  /** Whether a bare `${NAME}` placeholder had no value and no fallback. */
  unresolved: boolean
}

/**
 * Replaces the environment placeholders of one `.npmrc` value: `${NAME}`,
 * npm's `${NAME?}`, and pnpm's `${NAME-default}` / `${NAME:-default}`
 * fallbacks. An odd number of backslashes before `$` keeps the placeholder
 * literal, with the backslashes halved. Bare unresolved placeholders become
 * empty in `value` and set `unresolved`; callers decide whether to drop the
 * entry or keep the empty replacement.
 */
export function expandNpmrcEnv (text: string, env: NodeJS.ProcessEnv): ExpandedNpmrcEnv {
  let unresolved = false
  const value = text.replace(/(?<!\\)(\\*)\$\{([^${}]+)\}/g, (match, escape: string, expression: string) => {
    if (escape.length % 2 === 1) return match.slice((escape.length + 1) / 2)
    const expanded = expandExpression(expression, env)
    if (expanded.unresolved) unresolved = true
    return `${escape.slice(escape.length / 2)}${expanded.value}`
  })
  return { value, unresolved }
}

function expandExpression (expression: string, env: NodeJS.ProcessEnv): ExpandedNpmrcEnv {
  const dash = expression.indexOf('-')
  if (dash === -1) {
    const optional = expression.endsWith('?')
    const name = optional ? expression.slice(0, -1) : expression
    const resolved = env[name]
    return resolved != null
      ? { value: resolved, unresolved: false }
      : { value: '', unresolved: !optional }
  }
  const fallbackOnEmpty = expression[dash - 1] === ':'
  const variable = env[expression.slice(0, fallbackOnEmpty ? dash - 1 : dash)]
  const fallback = expression.slice(dash + 1)
  return { value: (fallbackOnEmpty ? variable || undefined : variable) ?? fallback, unresolved: false }
}
