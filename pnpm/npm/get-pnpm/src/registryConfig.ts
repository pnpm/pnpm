import path from 'node:path'

import { type PnpmRegistryConfig, type PnpmRegistryConfigOptions, projectRegistryAccess } from './pnpmConfig.js'
import { findWorkspaceDir, readWorkspaceManifest } from './projectPin.js'
import { DEFAULT_REGISTRY, normalizeRegistry } from './registry.js'

export interface ResolveRegistryConfigOptions extends Omit<PnpmRegistryConfigOptions, 'readProjectNpmrc'> {
  /** Override the workspace registry. */
  registry?: string
  /** Stop at this directory when searching for the workspace. */
  root?: string
  /** Allow literal credentials from the project .npmrc. Off by default. */
  readProjectNpmrc?: boolean
  onWarning?: (message: string) => void
  onWorkspaceRegistry?: (file: string) => void
}

/**
 * Resolve the registry and access settings for a signature-verified download.
 * Only an override or the nearest workspace can select a mirror. Environment
 * variables and .npmrc settings can supply credentials but cannot reroute it.
 */
export function resolveRegistryConfig (opts: ResolveRegistryConfigOptions = {}): PnpmRegistryConfig {
  const cwd = path.resolve(opts.cwd ?? process.cwd())
  const root = opts.root == null ? undefined : path.resolve(opts.root)
  const relative = root == null ? '' : path.relative(root, cwd)
  const outside = relative === '..' || relative.startsWith(`..${path.sep}`) || path.isAbsolute(relative)
  const workspace = outside ? undefined : findWorkspaceDir(cwd, root)
  const registry = opts.registry?.trim() || workspaceRegistry(workspace, opts) || DEFAULT_REGISTRY
  const url = registryUrl(registry)
  if (url.protocol === 'http:') opts.onWarning?.('The registry uses HTTP. The pnpm version it resolves can be changed in transit.')
  return projectRegistryAccess(normalizeRegistry(url.href), { ...opts, readProjectNpmrc: opts.readProjectNpmrc === true }, outside ? undefined : workspace ?? cwd)
}

function workspaceRegistry (dir: string | undefined, opts: ResolveRegistryConfigOptions): string | undefined {
  if (dir == null) return undefined
  const file = path.join(dir, 'pnpm-workspace.yaml')
  let registry: unknown
  try {
    registry = readWorkspaceManifest(dir).registry
  } catch {
    // Parser diagnostics can quote credentials from the file.
    opts.onWarning?.(`Could not read or parse ${file}. Using ${DEFAULT_REGISTRY} to download pnpm.`)
    return undefined
  }
  if (registry == null) return undefined
  if (typeof registry !== 'string' || registry.includes('${')) {
    opts.onWarning?.(`Expected a literal registry URL in ${file}. Using ${DEFAULT_REGISTRY} to download pnpm.`)
    return undefined
  }
  if (!registry.trim()) return undefined
  opts.onWorkspaceRegistry?.(file)
  return registry.trim()
}

function registryUrl (value: string): URL {
  if (!URL.canParse(value)) throw new Error('Invalid registry URL. Expected an absolute http(s) URL.')
  const url = new URL(value)
  if (url.protocol !== 'https:' && url.protocol !== 'http:') throw new Error('Only http and https registries are supported.')
  if (url.username || url.password) throw new Error('The registry URL must not contain credentials.')
  if (value.includes('?') || value.includes('#')) throw new Error('The registry URL must not contain a query string or fragment.')
  return url
}
