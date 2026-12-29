import type { DevEngines, EngineDependency, ProjectManifest } from '@pnpm/types'
import semver from 'semver'

type RuntimeOnFail = 'ignore' | 'warn' | 'error' | 'download'

interface DeclaredNodeRuntime {
  version: string | undefined
  downloaded: boolean
  specifier: string
}

/**
 * The Node.js version declared by `devEngines.runtime` or `engines.runtime`,
 * in that precedence order. A range names a version only when pnpm downloads
 * it, since a range it does not download stands for the system Node.js.
 */
export function getNodeVersionFromEnginesRuntime (
  manifest: ProjectManifest,
  dependencyGroup?: 'dependencies' | 'devDependencies',
  onFailOverride?: RuntimeOnFail
): string | undefined {
  return findDeclaredNodeRuntime(manifest, onFailOverride, dependencyGroup)?.version
}

/**
 * The Node.js version for the included dependency groups, checking each group's
 * exact runtime dependency and downloaded runtime before moving to the next
 * group. A non-downloaded runtime range is considered last, as in configuration
 * resolution. An enabled direct Node.js runtime dependency replaces its
 * group's engines runtime declaration, so a range yields no version until the
 * lockfile resolves it.
 */
export function getIncludedNodeVersionFromEnginesRuntime (
  manifest: ProjectManifest,
  onFailOverride: RuntimeOnFail | undefined,
  dependencyGroups: readonly ('dependencies' | 'devDependencies')[]
): string | undefined {
  for (const dependencyGroup of dependencyGroups) {
    const version = getGroupDownloadedNodeVersion(manifest, onFailOverride, dependencyGroup)
    if (version != null) return version
  }
  for (const dependencyGroup of dependencyGroups) {
    if (hasEnabledDirectNodeRuntimeDependency(manifest, onFailOverride, dependencyGroup)) continue
    const version = getNodeVersionFromEnginesRuntime(manifest, dependencyGroup, onFailOverride)
    if (version != null) return version
  }
  return undefined
}

function getGroupDownloadedNodeVersion (
  manifest: ProjectManifest,
  onFailOverride: RuntimeOnFail | undefined,
  dependencyGroup: 'dependencies' | 'devDependencies'
): string | undefined {
  const exactVersion = getExactNodeVersionFromRuntimeDependency(manifest, onFailOverride, dependencyGroup)
  if (exactVersion != null) return exactVersion
  if (hasEnabledDirectNodeRuntimeDependency(manifest, onFailOverride, dependencyGroup)) return undefined
  return getDownloadedNodeVersionFromEnginesField(manifest, onFailOverride, dependencyGroup)
}

/**
 * {@link getNodeVersionFromEnginesRuntime} when pnpm downloads that Node.js,
 * with `onFailOverride` (the `runtimeOnFail` setting) replacing the entry's
 * `onFail`. `undefined` when the project runs on the system Node.js.
 */
export function getDownloadedNodeVersionFromEnginesRuntime (
  manifest: ProjectManifest,
  onFailOverride?: RuntimeOnFail,
  dependencyGroup?: 'dependencies' | 'devDependencies'
): string | undefined {
  return findDownloadedNodeRuntime(manifest, onFailOverride, dependencyGroup)?.version
}

/**
 * {@link getDownloadedNodeVersionFromEnginesRuntime} that reads only the
 * `engines.runtime` and `devEngines.runtime` fields, not a `runtime:`
 * dependency, whose locked version may differ from its range's lower bound.
 */
export function getDownloadedNodeVersionFromEnginesField (
  manifest: ProjectManifest,
  onFailOverride?: RuntimeOnFail,
  dependencyGroup?: 'dependencies' | 'devDependencies'
): string | undefined {
  return findDownloadedNodeRuntimeFromEngines(manifest, onFailOverride, dependencyGroup)?.version
}

/**
 * The exact Node.js version of a direct `runtime:` or `tool:` dependency in an
 * included dependency group. A range is omitted because its locked or resolved
 * version may be higher than its lower bound.
 */
export function getExactNodeVersionFromRuntimeDependency (
  manifest: ProjectManifest,
  onFailOverride?: RuntimeOnFail,
  dependencyGroup?: 'dependencies' | 'devDependencies'
): string | undefined {
  const dependencyFields = runtimeDependencyFields(dependencyGroup)
  for (const dependencyField of dependencyFields) {
    const specifier = manifest[dependencyField]?.node
    if (typeof specifier !== 'string') continue
    if (isRuntimeDependencyDisabledByOverride(manifest, dependencyField, specifier, onFailOverride)) continue
    const version = exactRuntimeVersion(specifier)
    if (version != null) return version
  }
  return undefined
}

export function getDownloadedNodeRuntimeSpecifierFromEnginesRuntime (
  manifest: ProjectManifest,
  onFailOverride?: RuntimeOnFail,
  dependencyGroup?: 'dependencies' | 'devDependencies'
): string | undefined {
  return findDownloadedNodeRuntime(manifest, onFailOverride, dependencyGroup)?.specifier
}

interface DownloadedNodeRuntime {
  specifier: string
  version: string
}

function findDownloadedNodeRuntime (
  manifest: ProjectManifest,
  onFailOverride?: RuntimeOnFail,
  dependencyGroup?: 'dependencies' | 'devDependencies'
): DownloadedNodeRuntime | undefined {
  return findDownloadedNodeRuntimeFromDependencies(manifest, onFailOverride, dependencyGroup) ??
    findDownloadedNodeRuntimeFromEngines(manifest, onFailOverride, dependencyGroup)
}

function findDownloadedNodeRuntimeFromDependencies (
  manifest: ProjectManifest,
  onFailOverride?: RuntimeOnFail,
  dependencyGroup?: 'dependencies' | 'devDependencies'
): DownloadedNodeRuntime | undefined {
  const dependencyFields = runtimeDependencyFields(dependencyGroup)
  for (const dependencyField of dependencyFields) {
    const specifier = manifest[dependencyField]?.node
    if (typeof specifier !== 'string') continue
    if (isRuntimeDependencyDisabledByOverride(manifest, dependencyField, specifier, onFailOverride)) continue
    const version = downloadedRuntimeVersion(specifier)
    if (version != null) return { specifier, version }
  }
  return undefined
}

function isRuntimeDependencyDisabledByOverride (
  manifest: ProjectManifest,
  dependencyField: 'dependencies' | 'devDependencies',
  specifier: string,
  onFailOverride: RuntimeOnFail | undefined
): boolean {
  if (onFailOverride == null || onFailOverride === 'download') return false
  if (!specifier.startsWith('runtime:')) return false
  const enginesField = dependencyField === 'dependencies' ? 'engines' : 'devEngines'
  const enginesRuntime = manifest[enginesField]?.runtime
  const runtimes = Array.isArray(enginesRuntime) ? enginesRuntime : enginesRuntime == null ? [] : [enginesRuntime]
  return runtimes.some(runtime => runtime?.name === 'node')
}

function findDownloadedNodeRuntimeFromEngines (
  manifest: ProjectManifest,
  onFailOverride?: RuntimeOnFail,
  dependencyGroup?: 'dependencies' | 'devDependencies'
): DownloadedNodeRuntime | undefined {
  const enginesFields = dependencyGroup === 'dependencies'
    ? ['engines'] as const
    : dependencyGroup === 'devDependencies'
      ? ['devEngines'] as const
      : ['engines', 'devEngines'] as const
  for (const enginesFieldName of enginesFields) {
    const runtime = declaredNodeRuntime(manifest[enginesFieldName]?.runtime, onFailOverride)
    if (runtime?.downloaded && runtime.version != null) {
      return { specifier: `runtime:${runtime.specifier}`, version: runtime.version }
    }
  }
  return undefined
}

function hasEnabledDirectNodeRuntimeDependency (
  manifest: ProjectManifest,
  onFailOverride: RuntimeOnFail | undefined,
  dependencyGroup?: 'dependencies' | 'devDependencies'
): boolean {
  for (const dependencyField of runtimeDependencyFields(dependencyGroup)) {
    const specifier = manifest[dependencyField]?.node
    if (typeof specifier !== 'string') continue
    if (runtimeSpecifierVersion(specifier) == null) continue
    if (isRuntimeDependencyDisabledByOverride(manifest, dependencyField, specifier, onFailOverride)) continue
    if (matchesEnginesRuntimeDeclaration(manifest, dependencyField, specifier)) continue
    return true
  }
  return false
}

/**
 * Manifest readers add the engines runtime declaration as a direct runtime
 * dependency when the project declares none. Such a dependency does not
 * override its own declaration.
 */
function matchesEnginesRuntimeDeclaration (
  manifest: ProjectManifest,
  dependencyField: 'dependencies' | 'devDependencies',
  specifier: string
): boolean {
  const enginesField = dependencyField === 'dependencies' ? 'engines' : 'devEngines'
  const declared = declaredNodeRuntime(manifest[enginesField]?.runtime, undefined)
  return declared != null && specifier === `runtime:${declared.specifier}`
}

function runtimeDependencyFields (dependencyGroup?: 'dependencies' | 'devDependencies'): readonly ('dependencies' | 'devDependencies')[] {
  return dependencyGroup === 'dependencies'
    ? ['dependencies'] as const
    : dependencyGroup === 'devDependencies'
      ? ['devDependencies'] as const
      : ['dependencies', 'devDependencies'] as const
}

function runtimeSpecifierVersion (specifier: string): string | undefined {
  return specifier.startsWith('runtime:')
    ? specifier.slice('runtime:'.length)
    : specifier.startsWith('tool:')
      ? specifier.slice('tool:'.length)
      : undefined
}

function exactRuntimeVersion (specifier: string): string | undefined {
  const version = runtimeSpecifierVersion(specifier)
  if (version == null) return undefined
  return semver.valid(version) ?? undefined
}

function downloadedRuntimeVersion (specifier: string): string | undefined {
  const version = runtimeSpecifierVersion(specifier)
  if (version == null || semver.validRange(version) == null) return undefined
  return semver.minVersion(version)?.version
}

function findDeclaredNodeRuntime (
  manifest: ProjectManifest,
  onFailOverride?: RuntimeOnFail,
  dependencyGroup?: 'dependencies' | 'devDependencies'
): DeclaredNodeRuntime | undefined {
  const enginesFields = dependencyGroup === 'dependencies'
    ? ['engines'] as const
    : dependencyGroup === 'devDependencies'
      ? ['devEngines'] as const
      : ['devEngines', 'engines'] as const
  for (const enginesFieldName of enginesFields) {
    const declared = declaredNodeRuntime(manifest[enginesFieldName]?.runtime, onFailOverride)
    if (declared != null) return declared
  }
  return undefined
}

/**
 * Returns undefined when this runtime field names no usable Node.js version,
 * so the next field is consulted. A defined result ends the search, even when
 * the version it carries is undefined.
 */
function declaredNodeRuntime (
  enginesRuntime: DevEngines['runtime'],
  onFailOverride: RuntimeOnFail | undefined
): DeclaredNodeRuntime | undefined {
  if (enginesRuntime == null) return undefined
  const runtimes: Array<EngineDependency | null> = Array.isArray(enginesRuntime) ? enginesRuntime : [enginesRuntime]
  const nodeRuntime = runtimes.find((runtime) => runtime?.name === 'node')
  if (typeof nodeRuntime?.version !== 'string') return undefined
  const version = nodeRuntime.version.trim()
  if (!semver.validRange(version)) return undefined
  if ((onFailOverride ?? nodeRuntime.onFail) !== 'download') {
    return { version: semver.valid(version) ?? undefined, downloaded: false, specifier: version }
  }
  const minVersion = semver.minVersion(version)
  return minVersion != null ? { version: minVersion.version, downloaded: true, specifier: version } : undefined
}
