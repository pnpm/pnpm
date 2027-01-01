export interface ExpandedPlaceholders {
  value: string
  /** Whether a bare `${NAME}` names an unset or empty variable. */
  hasUnsetVariable: boolean
}

/**
 * Replaces `${NAME}`, and npm's `${NAME?}`, with the variable, or with nothing
 * when it is unset. As in pnpm, a bare `${NAME}` that is empty counts as
 * unset. `${NAME-fallback}` falls back when the variable is unset,
 * and `${NAME:-fallback}` also when it is empty, as in pnpm. As in pnpm, an odd
 * number of backslashes before `$` keeps the placeholder literal, and the
 * backslashes are halved.
 */
export function expandEnvPlaceholders (value: string, env: NodeJS.ProcessEnv): ExpandedPlaceholders {
  let hasUnsetVariable = false
  const expanded = value.replace(/(?<!\\)(\\*)\$\{([^${}]+)\}/g, (match, escape: string, expression: string) => {
    if (escape.length % 2 === 1) return match.slice((escape.length + 1) / 2)
    const resolved = expandExpression(expression, env)
    if (resolved == null) hasUnsetVariable = true
    return `${escape.slice(escape.length / 2)}${resolved ?? ''}`
  })
  return { value: expanded, hasUnsetVariable }
}

/** The value of one placeholder, or `undefined` for a bare `${NAME}` that is unset or empty. */
function expandExpression (expression: string, env: NodeJS.ProcessEnv): string | undefined {
  const dash = expression.indexOf('-')
  if (dash === -1) {
    return expression.endsWith('?') ? env[expression.slice(0, -1)] ?? '' : env[expression] || undefined
  }
  const fallbackOnEmpty = expression[dash - 1] === ':'
  const variable = env[expression.slice(0, fallbackOnEmpty ? dash - 1 : dash)]
  const fallback = expression.slice(dash + 1)
  return (fallbackOnEmpty ? variable || undefined : variable) ?? fallback
}
