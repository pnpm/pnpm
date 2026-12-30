import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'

import semver from 'semver'

import { dirFromEnv } from './windowsEnv.js'

/**
 * Shim scripts (npm's `.cmd` files, Corepack's) name their target inside;
 * anything larger than this is a real executable, not a script.
 */
const SHIM_SCRIPT_MAX_SIZE = 64 * 1024

/**
 * How a `pnpm` outside the pnpm home directory got onto PATH, as far as its
 * location and, for a shim script, its contents tell.
 */
export type InstallOrigin = 'npm' | 'homebrew' | 'corepack' | 'volta' | 'scoop' | 'unknown'

/** A `pnpm` that a PATH lookup finds ahead of the one `pnpm setup` installed. */
export interface ShadowingPnpm {
  executable: string
  origin: InstallOrigin
  /**
   * Whether `$PNPM_HOME/bin` is on PATH at all, behind `executable`. When it
   * is not, PATH has yet to be set up, and the shell will find the right pnpm
   * once the directory is added ahead of `executable`.
   */
  binOnPath: boolean
  /** The shell this result applies to when the Windows lookups differ. */
  shell?: 'Command Prompt' | 'PowerShell'
}

const REMOVAL_COMMANDS: Record<InstallOrigin, string | undefined> = {
  npm: 'npm uninstall -g pnpm',
  homebrew: 'brew uninstall pnpm',
  corepack: 'corepack disable pnpm',
  volta: 'volta uninstall pnpm',
  scoop: 'scoop uninstall pnpm',
  unknown: undefined,
}

const ORIGIN_DESCRIPTIONS: Record<InstallOrigin, string> = {
  npm: 'installed with npm',
  homebrew: 'installed with Homebrew',
  corepack: 'a Corepack shim',
  volta: 'installed with Volta',
  scoop: 'installed with Scoop',
  unknown: 'not installed by pnpm',
}

/** The releases whose `pnpm setup` expands nested %NAME% references on Windows. */
const WINDOWS_DIR_ENV_VERSIONS = '>=11.28.1 <12.0.0-0 || >=12.8.0'

/**
 * Where `pnpm setup` installs: `PNPM_HOME`, or pnpm's default for the
 * platform, resolved the way pnpm resolves it.
 */
export function pnpmHomeDir (env: NodeJS.ProcessEnv, platform: NodeJS.Platform, version: string): string {
  const expand = platform === 'win32' && semver.satisfies(version, WINDOWS_DIR_ENV_VERSIONS, { includePrerelease: true })
  const pnpmHome = dirFromEnv('PNPM_HOME', env, expand)
  if (pnpmHome) return pnpmHome
  const dataHome = dirFromEnv('XDG_DATA_HOME', env, expand)
  if (dataHome) return path.join(dataHome, 'pnpm')
  switch (platform) {
    case 'darwin': return path.join(os.homedir(), 'Library', 'pnpm')
    case 'win32': {
      const localAppData = dirFromEnv('LOCALAPPDATA', env, expand)
      return localAppData ? path.join(localAppData, 'pnpm') : path.join(os.homedir(), '.pnpm')
    }
    default: return path.join(os.homedir(), '.local', 'share', 'pnpm')
  }
}

/**
 * The `pnpm` each shell would find ahead of the one `pnpm setup` installed
 * under `pnpmHome`. Shells whose results have the same fix share a single one.
 *
 * A `pnpm` from another installer (npm, Homebrew, Corepack, Volta, Scoop)
 * that sits ahead of `$PNPM_HOME/bin` on PATH keeps running after the
 * installer reports success, so every version it installs looks like it
 * never took.
 *
 * A `pnpm` in `$PNPM_HOME/bin`, in `$PNPM_HOME` itself (which the v10 layout
 * linked into directly), or a symlink resolving into either, is pnpm's own
 * and never shadows.
 */
export function findShadowingPnpm (
  pnpmHome: string,
  opts: { pathEnv: string | undefined, platform?: NodeJS.Platform, pathExt?: string | undefined }
): ShadowingPnpm[] {
  if (opts.pathEnv == null) return []
  const platform = opts.platform ?? process.platform
  if (platform !== 'win32') {
    const shadowing = findShadowingExecutable(lookUpAll(opts.pathEnv.split(':'), platform, ['pnpm']), pnpmHome)
    return shadowing == null ? [] : [shadowing]
  }

  const pathExt = opts.pathExt ?? process.env.PATHEXT ?? '.EXE;.CMD;.BAT;.COM'
  const names = pathExt.split(';').filter(Boolean).map((ext) => `pnpm${ext}`)
  // PowerShell tries .ps1 before PATHEXT in each directory, even when PATHEXT omits it.
  const powerShellNames = ['pnpm.ps1', ...names.filter((name) => name.toLowerCase() !== 'pnpm.ps1')]
  const candidates = lookUpAll(opts.pathEnv.split(';'), platform, powerShellNames)
  const powerShell = findShadowingExecutable(candidates, pnpmHome)
  if (!opts.pathEnv.includes('"') && !candidates.some((file) => path.extname(file).toLowerCase() === '.ps1')) {
    return powerShell == null ? [] : [powerShell]
  }

  const commandPrompt = findShadowingExecutable(lookUpAll(splitCommandPromptPath(opts.pathEnv), platform, names), pnpmHome)
  return mergeWindowsShadowingResults(commandPrompt, powerShell)
}

function mergeWindowsShadowingResults (
  commandPrompt: ShadowingPnpm | undefined,
  powerShell: ShadowingPnpm | undefined
): ShadowingPnpm[] {
  if (commandPrompt != null && powerShell != null && haveSameFix(commandPrompt, powerShell)) return [commandPrompt]
  const matches: ShadowingPnpm[] = []
  if (commandPrompt != null) matches.push({ ...commandPrompt, shell: 'Command Prompt' })
  if (powerShell != null) matches.push({ ...powerShell, shell: 'PowerShell' })
  return matches
}

/** npm and Corepack write a shim for each shell into one directory, and one fix covers them all. */
function haveSameFix (left: ShadowingPnpm, right: ShadowingPnpm): boolean {
  return left.origin === right.origin &&
    left.binOnPath === right.binOnPath &&
    path.dirname(left.executable) === path.dirname(right.executable)
}

function findShadowingExecutable ([executable, ...others]: string[], pnpmHome: string): ShadowingPnpm | undefined {
  if (executable == null || isOwnPnpm(executable, pnpmHome)) return undefined
  return {
    executable,
    origin: detectInstallOrigin(executable),
    binOnPath: others.some((candidate) => isOwnPnpm(candidate, pnpmHome)),
  }
}

/**
 * The warning to print once `pnpm setup` installed under `pnpmHome` and
 * `shadowing` still answers to `pnpm`. Without `modifiedPath`, setup left the
 * shell config alone, so no new shell adds `$PNPM_HOME/bin` by itself.
 */
export function renderShadowingPnpmWarning (
  shadowing: ShadowingPnpm,
  pnpmHome: string,
  { modifiedPath = true }: { modifiedPath?: boolean } = {}
): string {
  const bin = path.join(pnpmHome, 'bin')
  const origin = ORIGIN_DESCRIPTIONS[shadowing.origin]
  const reorder = `move ${bin} ahead of ${path.dirname(shadowing.executable)} in PATH`
  const removal = REMOVAL_COMMANDS[shadowing.origin]
  const fix = removal != null ? `run "${removal}" or ${reorder}` : reorder
  const location = shadowing.shell == null ? 'on PATH' : `in ${shadowing.shell}`
  const shell = shadowing.shell ?? 'Your shell'
  if (shadowing.binOnPath) {
    return `Warning: "pnpm" ${location} is ${shadowing.executable} (${origin}), which comes before ${bin}.\n` +
      `${shell} keeps running that pnpm, not the one pnpm installed to ${bin}.\n` +
      `To finish switching, ${fix}.`
  }
  const when = modifiedPath ? 'Once a new shell adds it' : 'When you add it'
  return `Warning: "pnpm" ${location} is ${shadowing.executable} (${origin}), and ${bin} is not on PATH yet.\n` +
    `${when}, it has to come first: ${fix}.`
}

export function detectInstallOrigin (executable: string): InstallOrigin {
  return originFromPath(realpathOrSelf(executable)) ??
    originFromPath(executable) ??
    originFromShimScript(executable) ??
    'unknown'
}

/** Every `pnpm` in `directories`, in lookup order, the way the shell would find them. */
function lookUpAll (directories: string[], platform: NodeJS.Platform, names: string[]): string[] {
  return directories.flatMap((dir) => {
    const base = dir === '' ? '.' : dir
    const spellings = platform === 'win32' ? spellingsOnDisk(base) : undefined
    return names
      .map((name) => path.join(base, spellings?.get(name.toLowerCase()) ?? name))
      .filter((candidate) => isExecutableFile(candidate, platform))
  })
}

/** The directories Command Prompt reads from `pathEnv`. It drops the quotes and keeps a `;` between them. */
function splitCommandPromptPath (pathEnv: string): string[] {
  const directories: string[] = []
  let directory = ''
  let quoted = false
  for (const char of pathEnv) {
    if (char === '"') {
      quoted = !quoted
    } else if (char === ';' && !quoted) {
      directories.push(directory)
      directory = ''
    } else {
      directory += char
    }
  }
  directories.push(directory)
  return directories
}

/**
 * The names in `dir` keyed by their lower case form. Windows matches
 * `pnpm.CMD` from PATHEXT to `pnpm.cmd` on disk, and the warning should name
 * the file as it is spelled there.
 */
function spellingsOnDisk (dir: string): Map<string, string> {
  try {
    return new Map(fs.readdirSync(dir).map((entry) => [entry.toLowerCase(), entry]))
  } catch {
    return new Map()
  }
}

function isExecutableFile (file: string, platform: NodeJS.Platform): boolean {
  try {
    if (!fs.statSync(file).isFile()) return false
    if (platform !== 'win32') fs.accessSync(file, fs.constants.X_OK)
    return true
  } catch {
    return false
  }
}

function originFromPath (executable: string): InstallOrigin | undefined {
  const components = executable.split(/[\\/]/).map((component) => component.toLowerCase())
  const follows = (first: string, second: string): boolean =>
    components.some((component, index) => component === first && components[index + 1] === second)
  if (follows('cellar', 'pnpm')) return 'homebrew'
  if (components.includes('corepack')) return 'corepack'
  if (components.includes('.volta')) return 'volta'
  if (components.includes('scoop')) return 'scoop'
  if (follows('node_modules', 'pnpm')) return 'npm'
  return undefined
}

function originFromShimScript (executable: string): InstallOrigin | undefined {
  let script: string
  try {
    if (fs.statSync(executable).size > SHIM_SCRIPT_MAX_SIZE) return undefined
    script = fs.readFileSync(executable, 'utf8')
  } catch {
    return undefined
  }
  if (script.includes('corepack')) return 'corepack'
  if (script.includes('node_modules/pnpm/') || script.includes('node_modules\\pnpm\\')) return 'npm'
  return undefined
}

function isOwnPnpm (executable: string, pnpmHome: string): boolean {
  const ownDirs = [path.join(pnpmHome, 'bin'), pnpmHome]
  const dirs = [path.dirname(executable), path.dirname(realpathOrSelf(executable))]
  return dirs.some((dir) => ownDirs.some((own) => sameDir(dir, own)))
}

function sameDir (left: string, right: string): boolean {
  return path.relative(left, right) === '' || path.relative(realpathOrSelf(left), realpathOrSelf(right)) === ''
}

function realpathOrSelf (file: string): string {
  try {
    return fs.realpathSync(file)
  } catch {
    return file
  }
}
