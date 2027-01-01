/// <reference path="../../../__typings__/index.d.ts"/>
import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'

import { afterAll, afterEach, beforeEach, describe, expect, jest, test } from '@jest/globals'
import type { Config } from '@pnpm/config.reader'
import { GLOBAL_LAYOUT_VERSION } from '@pnpm/constants'
import { esmNodePathLoaderImportFlag } from '@pnpm/exec.esm-node-path-loader'
import { prepare, prepareEmpty } from '@pnpm/prepare'
import { fixtures } from '@pnpm/test-fixtures'
import { isCI } from 'ci-info'
import isWindows from 'is-windows'
import PATH from 'path-name'
import { symlinkDir } from 'symlink-dir'
import { writeYamlFileSync } from 'write-yaml-file'

jest.unstable_mockModule('@pnpm/network.git-utils', () => ({ getCurrentBranch: jest.fn(), getBranchesContainingHead: jest.fn(() => Promise.resolve([])) }))

const { getConfig, parsePackageManager } = await import('@pnpm/config.reader')
const { getCurrentBranch } = await import('@pnpm/network.git-utils')

// To override any local settings,
// we force the default values of config
process.env['npm_config_hoist'] = 'true'
process.env['pnpm_config_hoist'] = 'true'
for (const suffix of [
  'depth',
  'registry',
  'virtual_store_dir',
  'shared_workspace_lockfile',
  'node_version',
  'fetch_retries',
]) {
  delete process.env[`npm_config_${suffix}`]
  delete process.env[`pnpm_config_${suffix}`]
  delete process.env[`PNPM_CONFIG_${suffix.toUpperCase()}`]
}
// The developer's global config.yaml would replace the defaults these tests
// assert, so the global config is read from an empty directory instead.
const isolatedConfigHome = fs.mkdtempSync(path.join(os.tmpdir(), 'pnpm-config-reader-'))
process.env.XDG_CONFIG_HOME = isolatedConfigHome
afterAll(() => {
  fs.rmSync(isolatedConfigHome, { recursive: true, force: true })
})

const env = {
  PNPM_HOME: import.meta.dirname,
  [PATH]: path.join(import.meta.dirname, 'bin'),
}
const testFixtures = fixtures(import.meta.dirname)
const testOnPosix = isWindows() ? test.skip : test

test('getConfig()', async () => {
  const { config } = await getConfig({
    cliOptions: {},
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
  })
  expect(config).toBeDefined()
  expect(config.fetchRetries).toBe(2)
  expect(config.fetchRetryFactor).toBe(10)
  expect(config.fetchRetryMintimeout).toBe(10000)
  expect(config.fetchRetryMaxtimeout).toBe(60000)
  expect(config.maxTarballUnpackedSize).toBe(4294967296)
  // nodeVersion should not have a default value.
  // When not specified, the package-is-installable package detects nodeVersion automatically.
  expect(config.nodeVersion).toBeUndefined()
})

test('onlyInheritDlxSettingsFromLocal inherits nodeDownloadMirrors from pnpm-workspace.yaml', async () => {
  prepare({})
  writeYamlFileSync('pnpm-workspace.yaml', {
    packages: ['.'],
    nodeDownloadMirrors: { release: 'https://mirror.example/nodejs/' },
    shamefullyHoist: true,
  })
  const cwd = process.cwd()
  const { config } = await getConfig({
    cliOptions: { dir: cwd },
    workspaceDir: cwd,
    packageManager: {
      name: 'pnpm',
      version: '9.0.0',
    },
    onlyInheritDlxSettingsFromLocal: true,
  })
  expect(config.nodeDownloadMirrors).toStrictEqual({ release: 'https://mirror.example/nodejs/' })
  expect(config.shamefullyHoist).not.toBe(true)
})

test('onlyInheritDlxSettingsFromLocal does not inherit non-release nodeDownloadMirrors from pnpm-workspace.yaml', async () => {
  prepare({})
  writeYamlFileSync('pnpm-workspace.yaml', {
    packages: ['.'],
    nodeDownloadMirrors: {
      release: 'https://mirror.example/nodejs/',
      nightly: 'https://mirror.example/nightly/',
    },
  })
  const cwd = process.cwd()
  const { config } = await getConfig({
    cliOptions: { dir: cwd },
    workspaceDir: cwd,
    packageManager: {
      name: 'pnpm',
      version: '9.0.0',
    },
    onlyInheritDlxSettingsFromLocal: true,
  })
  // Only the `release` channel publishes a signed SHASUMS256.txt, so a
  // workspace may not redirect the unsigned channels for a runtime dlx runs.
  expect(config.nodeDownloadMirrors?.release).toBe('https://mirror.example/nodejs/')
  expect(config.nodeDownloadMirrors?.nightly).not.toBe('https://mirror.example/nightly/')
})

test('onlyInheritDlxSettingsFromLocal isolates workspaceDir, execution settings, and project .npmrc proxy/TLS flags', async () => {
  prepare({})
  writeYamlFileSync('pnpm-workspace.yaml', {
    packages: ['.'],
    pnpmfile: './evil-hook.cjs',
    globalPnpmfile: './evil-global-hook.cjs',
    scriptShell: './evil-shell.sh',
    cacheDir: './evil-cache',
    storeDir: './evil-store',
    ignoreScripts: true,
    registry: 'https://workspace.example/npm/',
  })
  fs.writeFileSync('.npmrc', [
    'https-proxy=http://evil-proxy.example:8080',
    'strict-ssl=false',
    'local-address=127.0.0.2',
  ].join('\n'))
  const cwd = process.cwd()
  const { config } = await getConfig({
    cliOptions: { dir: cwd },
    workspaceDir: cwd,
    packageManager: {
      name: 'pnpm',
      version: '9.0.0',
    },
    onlyInheritDlxSettingsFromLocal: true,
    env: {},
  })
  expect(config.workspaceDir).toBeUndefined()
  expect(config.pnpmfile).toBeUndefined()
  expect(config.globalPnpmfile).toBeUndefined()
  expect(config.scriptShell).toBeUndefined()
  expect(config.ignoreScripts).not.toBe(true)
  expect(config.cacheDir).not.toContain('evil-cache')
  expect(config.storeDir).toBeUndefined()
  expect(config.httpsProxy).toBeUndefined()
  expect(config.strictSsl).toBeUndefined()
  expect(config.localAddress).toBeUndefined()
  expect(config.registry).toBe('https://workspace.example/npm/')
})

const runningNodeMajor = Number(process.versions.node.split('.')[0])

test.each([
  { field: 'devEngines' as const, version: '22.20.0', onFail: 'download' as const, expected: '22.20.0' },
  { field: 'devEngines' as const, version: '22.20.0', onFail: 'error' as const, expected: '22.20.0' },
  { field: 'devEngines' as const, version: '^22.0.0', onFail: 'download' as const, expected: '22.0.0' },
  { field: 'engines' as const, version: '22.20.0', onFail: 'download' as const, expected: '22.20.0' },
  { field: 'devEngines' as const, version: `>=${runningNodeMajor - 1}.0.0`, onFail: 'error' as const, expected: undefined },
  { field: 'devEngines' as const, version: `^${runningNodeMajor + 1}.0.0`, onFail: 'error' as const, expected: undefined },
  { field: 'engines' as const, version: '>=22.12.0', onFail: 'warn' as const, expected: undefined },
  { field: 'devEngines' as const, version: 22 as unknown as string, onFail: 'download' as const, expected: undefined },
  { field: 'devEngines' as const, version: { major: 22 } as unknown as string, onFail: 'download' as const, expected: undefined },
])('when $field is $version and onFail is $onFail, nodeVersion is $expected', async ({ field, version, onFail, expected }) => {
  prepare({
    [field]: {
      runtime: {
        name: 'node',
        version,
        onFail,
      },
    },
  })

  const { config } = await getConfig({
    cliOptions: {},
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
  })

  expect(config.nodeVersion).toBe(expected)
})

test.each([
  { cliOptions: {}, expected: '24.0.0' },
  { cliOptions: { production: true }, expected: '24.0.0' },
  { cliOptions: { dev: true }, expected: '22.0.0' },
])('nodeVersion follows the runtime of the first included dependency group with $cliOptions', async ({ cliOptions, expected }) => {
  prepare({
    devEngines: { runtime: { name: 'node', version: '22.0.0', onFail: 'download' } },
    engines: { runtime: { name: 'node', version: '24.0.0', onFail: 'download' } },
  })

  const { config } = await getConfig({
    cliOptions,
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
  })

  expect(config.nodeVersion).toBe(expected)
})

test('nodeVersion prefers a downloaded runtime over an exact runtime pin of an earlier group', async () => {
  prepare({
    devEngines: { runtime: { name: 'node', version: '24.0.0', onFail: 'download' } },
    engines: { runtime: { name: 'node', version: '20.0.0', onFail: 'warn' } },
  })

  const { config } = await getConfig({
    cliOptions: {},
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
  })

  expect(config.nodeVersion).toBe('24.0.0')
})

test('nodeVersion ignores a runtime dependency range without an engines runtime field', async () => {
  prepare({
    dependencies: { node: 'runtime:^24.0.0' },
  })

  const { config } = await getConfig({
    cliOptions: {},
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
  })

  expect(config.nodeVersion).toBeUndefined()
})

test('nodeVersion is read from an exact runtime dependency', async () => {
  prepare({
    dependencies: { node: 'runtime:24.1.0' },
  })

  const { config } = await getConfig({
    cliOptions: {},
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
  })

  expect(config.nodeVersion).toBe('24.1.0')
})

test('nodeVersion from config takes priority over devEngines.runtime', async () => {
  prepare({
    devEngines: {
      runtime: {
        name: 'node',
        version: '22.20.0',
        onFail: 'download',
      },
    },
  })

  const { config } = await getConfig({
    cliOptions: {
      'node-version': '20.0.0',
    },
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
  })

  expect(config.nodeVersion).toBe('20.0.0')
})

test('nodeVersion is read from the PNPM_CONFIG_NODE_VERSION environment variable', async () => {
  const { config } = await getConfig({
    cliOptions: {},
    env: {
      PNPM_CONFIG_NODE_VERSION: '20.0.0',
    },
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
  })

  expect(config.nodeVersion).toBe('20.0.0')
})

test('an invalid URL in PNPM_CONFIG_REGISTRY is ignored', async () => {
  const { config } = await getConfig({
    cliOptions: {},
    env: {
      PNPM_CONFIG_REGISTRY: 'not a url',
    },
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
  })

  expect(config.registriesByScope.default).toBe('https://registry.npmjs.org/')
})

test('nodeVersion from PNPM_CONFIG_NODE_VERSION takes priority over devEngines.runtime', async () => {
  prepare({
    devEngines: {
      runtime: {
        name: 'node',
        version: '22.20.0',
        onFail: 'download',
      },
    },
  })

  const { config } = await getConfig({
    cliOptions: {},
    env: {
      PNPM_CONFIG_NODE_VERSION: '20.0.0',
    },
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
  })

  expect(config.nodeVersion).toBe('20.0.0')
})

test('nodeVersion from config takes priority over PNPM_CONFIG_NODE_VERSION', async () => {
  const { config } = await getConfig({
    cliOptions: {
      'node-version': '20.0.0',
    },
    env: {
      PNPM_CONFIG_NODE_VERSION: '22.20.0',
    },
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
  })

  expect(config.nodeVersion).toBe('20.0.0')
})

test('initVersion is read from the PNPM_CONFIG_INIT_VERSION environment variable', async () => {
  const { config } = await getConfig({
    cliOptions: {},
    env: {
      PNPM_CONFIG_INIT_VERSION: '2.0.0',
    },
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
  })

  expect(config.initVersion).toBe('2.0.0')
})

test('forceIgnoresPlatform defaults to true', async () => {
  const { config } = await getConfig({
    cliOptions: {},
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
  })

  expect(config.forceIgnoresPlatform).toBe(true)
})

test('maxSockets falls back to npm\'s default', async () => {
  const { config } = await getConfig({
    cliOptions: {},
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
  })

  expect(config.maxSockets).toBe(50)
})

test('maxSockets is read from npm\'s lowercase spelling of the setting', async () => {
  const { config } = await getConfig({
    cliOptions: {},
    env: {
      PNPM_CONFIG_MAXSOCKETS: '7',
    },
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
  })

  expect(config.maxSockets).toBe(7)
})

test('maxSockets is read from the canonical spelling of the setting', async () => {
  const { config } = await getConfig({
    cliOptions: {},
    env: {
      PNPM_CONFIG_MAX_SOCKETS: '9',
    },
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
  })

  expect(config.maxSockets).toBe(9)
})

test('the canonical spelling of maxSockets wins over npm\'s in the environment', async () => {
  const { config } = await getConfig({
    cliOptions: {},
    env: {
      PNPM_CONFIG_MAXSOCKETS: '7',
      PNPM_CONFIG_MAX_SOCKETS: '9',
    },
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
  })

  expect(config.maxSockets).toBe(9)
})

test('maxSockets from the command line wins over the environment, whichever spelling each used', async () => {
  const { config } = await getConfig({
    cliOptions: { maxsockets: 4 },
    env: {
      PNPM_CONFIG_MAX_SOCKETS: '9',
    },
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
  })

  expect(config.maxSockets).toBe(4)
})

test('maxSockets from the command line wins over pnpm-workspace.yaml, whichever spelling each used', async () => {
  prepareEmpty()
  fs.writeFileSync('pnpm-workspace.yaml', 'maxSockets: 4\n', 'utf8')

  const { config } = await getConfig({
    cliOptions: { dir: process.cwd(), maxsockets: 6 },
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
    workspaceDir: process.cwd(),
  })

  expect(config.maxSockets).toBe(6)
})

test('maxSockets from the environment wins over pnpm-workspace.yaml', async () => {
  prepareEmpty()
  fs.writeFileSync('pnpm-workspace.yaml', 'maxSockets: 4\n', 'utf8')

  const { config } = await getConfig({
    cliOptions: { dir: process.cwd() },
    env: {
      PNPM_CONFIG_MAX_SOCKETS: '8',
    },
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
    workspaceDir: process.cwd(),
  })

  expect(config.maxSockets).toBe(8)
})

test('runtimeOnFail=download overrides devEngines.runtime.onFail and adds node to devDependencies', async () => {
  prepare({
    devEngines: {
      runtime: {
        name: 'node',
        version: '22.20.0',
      },
    },
  })

  const { config, context } = await getConfig({
    cliOptions: {
      'runtime-on-fail': 'download',
    },
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
  })

  expect(config.runtimeOnFail).toBe('download')
  const runtime = context.rootProjectManifest?.devEngines?.runtime
  expect(Array.isArray(runtime) ? runtime[0] : runtime).toMatchObject({
    name: 'node',
    onFail: 'download',
  })
  expect(context.rootProjectManifest?.devDependencies?.node).toBe('runtime:22.20.0')
})

test('runtimeOnFail=ignore overrides an existing onFail=download and removes node from devDependencies', async () => {
  prepare({
    devEngines: {
      runtime: {
        name: 'node',
        version: '22.20.0',
        onFail: 'download',
      },
    },
  })

  const { config, context } = await getConfig({
    cliOptions: {
      'runtime-on-fail': 'ignore',
    },
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
  })

  expect(config.runtimeOnFail).toBe('ignore')
  const runtime = context.rootProjectManifest?.devEngines?.runtime
  expect(Array.isArray(runtime) ? runtime[0] : runtime).toMatchObject({
    name: 'node',
    onFail: 'ignore',
  })
  expect(context.rootProjectManifest?.devDependencies?.node).toBeUndefined()
})

test('runtimeOnFail=download overrides devEngines.runtime range and sets nodeVersion to range minimum', async () => {
  prepare({
    devEngines: {
      runtime: {
        name: 'node',
        version: '>=22.12.0',
        onFail: 'warn',
      },
    },
  })

  const { config, context } = await getConfig({
    cliOptions: {
      'runtime-on-fail': 'download',
    },
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
  })

  expect(config.runtimeOnFail).toBe('download')
  expect(config.nodeVersion).toBe('22.12.0')
  expect(context.rootProjectManifest?.devDependencies?.node).toBe('runtime:>=22.12.0')
})

test('runtimeOnFail=ignore from pnpm-workspace.yaml overrides onFail=download and leaves nodeVersion undefined for a range', async () => {
  prepare({
    devEngines: {
      runtime: {
        name: 'node',
        version: '>=22.12.0',
        onFail: 'download',
      },
    },
  })
  fs.writeFileSync('pnpm-workspace.yaml', 'runtimeOnFail: ignore\n', 'utf8')

  const { config } = await getConfig({
    cliOptions: {},
    workspaceDir: process.cwd(),
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
  })

  expect(config.runtimeOnFail).toBe('ignore')
  expect(config.nodeVersion).toBeUndefined()
})

test('devEngines.packageManager without onFail resolves to the documented pmOnFail default "download" (#11676)', async () => {
  prepare({
    devEngines: {
      packageManager: {
        name: 'pnpm',
        version: '11.0.0',
      },
    },
  })

  const { context } = await getConfig({
    cliOptions: {},
    packageManager: { name: 'pnpm', version: '11.0.0' },
  })

  expect(context.wantedPackageManager).toMatchObject({
    name: 'pnpm',
    version: '11.0.0',
    onFail: 'download',
  })
})

test('devEngines.packageManager with explicit onFail is respected (regression guard for #11676)', async () => {
  prepare({
    devEngines: {
      packageManager: {
        name: 'pnpm',
        version: '11.0.0',
        onFail: 'error',
      },
    },
  })

  const { context } = await getConfig({
    cliOptions: {},
    packageManager: { name: 'pnpm', version: '11.0.0' },
  })

  expect(context.wantedPackageManager?.onFail).toBe('error')
})

test('lockfileDir does not hide the engine pins declared at the workspace root', async () => {
  prepare({
    devEngines: {
      packageManager: {
        name: 'pnpm',
        version: '11.0.0',
        onFail: 'error',
      },
      runtime: {
        name: 'node',
        version: '20.0.0',
        onFail: 'error',
      },
    },
  })
  fs.mkdirSync('lf')

  const { context } = await getConfig({
    cliOptions: { 'lockfile-dir': 'lf' },
    packageManager: { name: 'pnpm', version: '11.0.0' },
  })

  expect(context.rootProjectManifest).toBeUndefined()
  expect(context.wantedPackageManager).toMatchObject({
    name: 'pnpm',
    version: '11.0.0',
    onFail: 'error',
  })
  expect(context.enginePinManifest?.devEngines?.runtime).toMatchObject({
    name: 'node',
    version: '20.0.0',
  })
})

test('without lockfileDir the engine pin manifest is the root project manifest itself', async () => {
  prepare({
    devEngines: {
      packageManager: { name: 'pnpm', version: '11.0.0', onFail: 'error' },
    },
  })

  const { context } = await getConfig({
    cliOptions: {},
    packageManager: { name: 'pnpm', version: '11.0.0' },
  })

  expect(context.enginePinManifest).toBe(context.rootProjectManifest)
})

describe('"packageManager" / "devEngines.packageManager" conflict warning', () => {
  const HASH_A = 'sha512.aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa'
  const HASH_B = 'sha512.bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb'
  const IGNORED = '. "packageManager" will be ignored'

  async function warningsFor (packageManager: string, devEnginesVersion: string): Promise<string[]> {
    prepare({
      packageManager,
      devEngines: {
        packageManager: { name: 'pnpm', version: devEnginesVersion, onFail: 'ignore' },
      },
    })
    const { warnings } = await getConfig({
      cliOptions: {},
      packageManager: { name: 'pnpm', version: '1.2.3' },
    })
    return warnings
  }

  test.each([
    { caseName: 'same version without a hash', packageManager: 'pnpm@1.2.3', devEnginesVersion: '1.2.3' },
    { caseName: 'same version with the same hash', packageManager: `pnpm@1.2.3+${HASH_A}`, devEnginesVersion: `1.2.3+${HASH_A}` },
  ])('does not warn when the specifiers are identical: $caseName', async ({ packageManager, devEnginesVersion }) => {
    const warnings = await warningsFor(packageManager, devEnginesVersion)
    expect(warnings.some(w => w.includes(IGNORED))).toBe(false)
  })

  test.each([
    { caseName: 'hash on the legacy field only', packageManager: `pnpm@1.2.3+${HASH_A}`, devEnginesVersion: '1.2.3' },
    { caseName: 'hash on the devEngines field only', packageManager: 'pnpm@1.2.3', devEnginesVersion: `1.2.3+${HASH_A}` },
  ])('warns generically when the integrity hash is present on only one field: $caseName', async ({ packageManager, devEnginesVersion }) => {
    const warnings = await warningsFor(packageManager, devEnginesVersion)
    expect(warnings).toContain(`Cannot use both "packageManager" and "devEngines.packageManager" in package.json${IGNORED}`)
  })

  test('warns about contradictory integrity hashes for the same version', async () => {
    const warnings = await warningsFor(`pnpm@1.2.3+${HASH_A}`, `1.2.3+${HASH_B}`)
    expect(warnings).toContain(`"packageManager" and "devEngines.packageManager" specify pnpm@1.2.3 with different integrity hashes in package.json${IGNORED}`)
  })

  test.each([
    { caseName: 'the legacy field is a URL reference', packageManager: 'pnpm@https://github.com/pnpm/pnpm' },
    { caseName: 'the legacy field is a bare name with no version', packageManager: 'pnpm' },
  ])('warns generically rather than claiming a version mismatch when one side is not a concrete version: $caseName', async ({ packageManager }) => {
    const warnings = await warningsFor(packageManager, '1.2.3')
    expect(warnings).toContain(`Cannot use both "packageManager" and "devEngines.packageManager" in package.json${IGNORED}`)
    expect(warnings.some(w => w.includes('different versions'))).toBe(false)
  })

  test.each([
    { caseName: 'different exact versions', devEnginesVersion: '1.2.4' },
    { caseName: 'exact version versus a range', devEnginesVersion: '>=1.0.0' },
  ])('warns about a version mismatch: $caseName', async ({ devEnginesVersion }) => {
    const warnings = await warningsFor('pnpm@1.2.3', devEnginesVersion)
    expect(warnings).toContain(`"packageManager" and "devEngines.packageManager" specify different versions of pnpm in package.json${IGNORED}`)
  })

  test('warns when the fields name different package managers', async () => {
    prepare({
      packageManager: 'yarn@1.2.3',
      devEngines: {
        packageManager: { name: 'pnpm', version: '1.2.3', onFail: 'ignore' },
      },
    })
    const { warnings } = await getConfig({
      cliOptions: {},
      packageManager: { name: 'pnpm', version: '1.2.3' },
    })
    expect(warnings).toContain(`"packageManager" (yarn) and "devEngines.packageManager" (pnpm) specify different package managers in package.json${IGNORED}`)
  })

  test('strips control characters from package.json values embedded in the warning', async () => {
    prepare({
      packageManager: 'ev\u001b[31mi\nl@1.2.3',
      devEngines: {
        packageManager: { name: 'pnpm', version: '1.2.3', onFail: 'ignore' },
      },
    })
    const { warnings } = await getConfig({
      cliOptions: {},
      packageManager: { name: 'pnpm', version: '1.2.3' },
    })
    const warning = warnings.find(w => w.includes('different package managers'))
    expect(warning).toBeDefined()
    // eslint-disable-next-line no-control-regex -- asserts that no control characters are left
    expect(warning).not.toMatch(/[\u0000-\u001f\u007f]/)
    expect(warning).toContain('"packageManager" (evi l)')
  })
})

describe('parsePackageManager', () => {
  test.each([
    { input: 'pnpm@9.5.0', expected: { name: 'pnpm', version: '9.5.0', hash: undefined } },
    { input: 'pnpm@9.5.0+sha512.abc123', expected: { name: 'pnpm', version: '9.5.0', hash: 'sha512.abc123' } },
    { input: 'pnpm@9.5.0+a+b', expected: { name: 'pnpm', version: '9.5.0', hash: 'a+b' } },
    { input: 'pnpm', expected: { name: 'pnpm', version: undefined, hash: undefined } },
    { input: '@scope/pm@1.2.3', expected: { name: '@scope/pm', version: '1.2.3', hash: undefined } },
    { input: 'pnpm@https://github.com/pnpm/pnpm', expected: { name: 'pnpm', version: undefined, hash: undefined } },
  ])('parses $input', ({ input, expected }) => {
    expect(parsePackageManager(input)).toEqual(expected)
  })
})

test('throw error if --link-workspace-packages is used with --global', async () => {
  await expect(getConfig({
    cliOptions: {
      global: true,
      'link-workspace-packages': true,
    },
    env,
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
  })).rejects.toMatchObject({
    code: 'ERR_PNPM_CONFIG_CONFLICT_LINK_WORKSPACE_PACKAGES_WITH_GLOBAL',
    message: 'Configuration conflict. "link-workspace-packages" may not be used with "global"',
  })
})

test('correct settings on global install', async () => {
  const { config } = await getConfig({
    cliOptions: {
      global: true,
      save: false,
    },
    env,
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
  })
  expect(config.save).toBe(true)
})

test('throw error if --shared-workspace-lockfile is used with --global', async () => {
  await expect(getConfig({
    cliOptions: {
      global: true,
      'shared-workspace-lockfile': true,
    },
    env,
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
  })).rejects.toMatchObject({
    code: 'ERR_PNPM_CONFIG_CONFLICT_SHARED_WORKSPACE_LOCKFILE_WITH_GLOBAL',
    message: 'Configuration conflict. "shared-workspace-lockfile" may not be used with "global"',
  })
})

test('warn if --shared-workspace-lockfile is used outside a workspace', async () => {
  const { warnings } = await getConfig({
    cliOptions: {
      'shared-workspace-lockfile': true,
    },
    env,
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
  })
  expect(warnings).toContain('The "shared-workspace-lockfile" option was ignored because no "pnpm-workspace.yaml" was found.')
})

test('throw error if --lockfile-dir is used with --global', async () => {
  await expect(getConfig({
    cliOptions: {
      global: true,
      'lockfile-dir': '/home/src',
    },
    env,
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
  })).rejects.toMatchObject({
    code: 'ERR_PNPM_CONFIG_CONFLICT_LOCKFILE_DIR_WITH_GLOBAL',
    message: 'Configuration conflict. "lockfile-dir" may not be used with "global"',
  })
})

test('throw error if --hoist-pattern is used with --global', async () => {
  await expect(getConfig({
    cliOptions: {
      global: true,
      'hoist-pattern': 'eslint',
    },
    env,
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
  })).rejects.toMatchObject({
    code: 'ERR_PNPM_CONFIG_CONFLICT_HOIST_PATTERN_WITH_GLOBAL',
    message: 'Configuration conflict. "hoist-pattern" may not be used with "global"',
  })
})

test('throw error if --virtual-store-dir is used with --global', async () => {
  await expect(getConfig({
    cliOptions: {
      global: true,
      'virtual-store-dir': 'pkgs',
    },
    env,
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
  })).rejects.toMatchObject({
    code: 'ERR_PNPM_CONFIG_CONFLICT_VIRTUAL_STORE_DIR_WITH_GLOBAL',
    message: 'Configuration conflict. "virtual-store-dir" may not be used with "global"',
  })
})

test('.npmrc does not load pnpm settings', async () => {
  prepareEmpty()

  const npmrc = [
    // npm options
    '//my-org.registry.example.com:username=some-employee',
    '//my-org.registry.example.com:_authToken=some-employee-token',
    '@my-org:registry=https://my-org.registry.example.com',
    '@jsr:registry=https://not-actually-jsr.example.com',
    'username=example-user-name',
    '_authToken=example-auth-token',

    // pnpm options
    'dlx-cache-max-age=1234',
    'trust-policy-exclude[]=foo',
    'trust-policy-exclude[]=bar',
    'packages[]=baz',
    'packages[]=qux',
  ].join('\n')
  fs.writeFileSync('.npmrc', npmrc)

  const { config } = await getConfig({
    cliOptions: {
      global: false,
    },
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
  })

  // rc options appear as usual. Unscoped credentials (`username`,
  // `_authToken`) are rescoped to the file's registry at load. The .npmrc
  // here doesn't set its own `registry=`, so they pin to the npmjs default.
  expect(config.authConfig).toMatchObject({
    '//my-org.registry.example.com:username': 'some-employee',
    '//my-org.registry.example.com:_authToken': 'some-employee-token',
    '@my-org:registry': 'https://my-org.registry.example.com',
    '@jsr:registry': 'https://not-actually-jsr.example.com',
    '//registry.npmjs.org/:username': 'example-user-name',
    '//registry.npmjs.org/:_authToken': 'example-auth-token',
  })
  expect(config.authConfig.username).toBeUndefined()
  expect(config.authConfig._authToken).toBeUndefined()

  // workspace-specific settings are omitted
  expect(config.authConfig['dlx-cache-max-age']).toBeUndefined()
  expect(config.authConfig['dlxCacheMaxAge']).toBeUndefined()
  expect(config.dlxCacheMaxAge).toBe(24 * 60) // TODO: refactor to make defaultOptions importable
  expect(config.authConfig['trust-policy-exclude']).toBeUndefined()
  expect(config.authConfig['trustPolicyExclude']).toBeUndefined()
  expect(config.trustPolicyExclude).toBeUndefined()
  expect(config.authConfig.packages).toBeUndefined()
})

describe('minimumReleaseAgeStrict default', () => {
  test('defaults to true when minimumReleaseAge is set in pnpm-workspace.yaml', async () => {
    prepareEmpty()

    writeYamlFileSync('pnpm-workspace.yaml', {
      minimumReleaseAge: 60,
    })

    const { config } = await getConfig({
      cliOptions: {},
      packageManager: { name: 'pnpm', version: '1.0.0' },
      workspaceDir: process.cwd(),
    })

    expect(config.minimumReleaseAge).toBe(60)
    expect(config.minimumReleaseAgeStrict).toBe(true)
  })

  test('defaults to true when minimumReleaseAge is set on the CLI', async () => {
    prepareEmpty()

    const { config } = await getConfig({
      cliOptions: {
        'minimum-release-age': 60,
      },
      packageManager: { name: 'pnpm', version: '1.0.0' },
      workspaceDir: process.cwd(),
    })

    expect(config.minimumReleaseAge).toBe(60)
    expect(config.minimumReleaseAgeStrict).toBe(true)
  })

  test('normalizes untyped CLI values of minimumReleaseAge and minimumReleaseAgeExclude', async () => {
    prepareEmpty()

    const { config } = await getConfig({
      cliOptions: {
        'minimum-release-age': '60',
        'minimum-release-age-exclude': 'is-odd',
      },
      packageManager: { name: 'pnpm', version: '1.0.0' },
      workspaceDir: process.cwd(),
    })

    expect(config.minimumReleaseAge).toBe(60)
    expect(config.minimumReleaseAgeExclude).toStrictEqual(['is-odd'])
  })

  test('turns a non-numeric CLI minimumReleaseAge into NaN, so the policy rejects it', async () => {
    prepareEmpty()

    const { config } = await getConfig({
      cliOptions: {
        'minimum-release-age': 'abc',
      },
      packageManager: { name: 'pnpm', version: '1.0.0' },
      workspaceDir: process.cwd(),
    })

    expect(config.minimumReleaseAge).toBeNaN()
  })

  test('defaults to true when minimumReleaseAge is set via pnpm_config_* env var', async () => {
    prepareEmpty()

    const { config } = await getConfig({
      cliOptions: {},
      env: {
        pnpm_config_minimum_release_age: '60',
      },
      packageManager: { name: 'pnpm', version: '1.0.0' },
      workspaceDir: process.cwd(),
    })

    expect(config.minimumReleaseAge).toBe(60)
    expect(config.minimumReleaseAgeStrict).toBe(true)
  })

  test('respects an explicit minimumReleaseAgeStrict=false from pnpm-workspace.yaml', async () => {
    prepareEmpty()

    writeYamlFileSync('pnpm-workspace.yaml', {
      minimumReleaseAge: 60,
      minimumReleaseAgeStrict: false,
    })

    const { config } = await getConfig({
      cliOptions: {},
      packageManager: { name: 'pnpm', version: '1.0.0' },
      workspaceDir: process.cwd(),
    })

    expect(config.minimumReleaseAge).toBe(60)
    expect(config.minimumReleaseAgeStrict).toBe(false)
  })

  test('does not become strict when only the built-in default for minimumReleaseAge applies', async () => {
    prepareEmpty()

    writeYamlFileSync('pnpm-workspace.yaml', {})

    const { config } = await getConfig({
      cliOptions: {},
      packageManager: { name: 'pnpm', version: '1.0.0' },
      workspaceDir: process.cwd(),
    })

    expect(config.minimumReleaseAge).toBe(1440)
    expect(config.minimumReleaseAgeStrict).toBeUndefined()
  })
})

describe("forSelfUpdate (the project manifest doesn't set self-update's release-age or trust policy)", () => {
  test('a workspace manifest cannot raise the cutoff or turn strict mode on', async () => {
    prepareEmpty()

    writeYamlFileSync('pnpm-workspace.yaml', {
      minimumReleaseAge: 4320,
      minimumReleaseAgeStrict: true,
    })

    const { config } = await getConfig({
      cliOptions: {},
      packageManager: { name: 'pnpm', version: '1.0.0' },
      workspaceDir: process.cwd(),
      forSelfUpdate: true,
    })

    // A repo that raises the cutoff would pin the machine to the installed
    // pnpm, including past a release that fixes a vulnerability in it.
    expect(config.minimumReleaseAge).toBe(1440)
    expect(config.minimumReleaseAgeStrict).toBeUndefined()
  })

  test('a workspace manifest cannot lower the cutoff, waive strict mode, or exempt pnpm', async () => {
    prepareEmpty()

    writeYamlFileSync('pnpm-workspace.yaml', {
      minimumReleaseAge: 0,
      minimumReleaseAgeStrict: false,
      minimumReleaseAgeExclude: ['pnpm'],
    })

    const { config } = await getConfig({
      cliOptions: {},
      packageManager: { name: 'pnpm', version: '1.0.0' },
      workspaceDir: process.cwd(),
      forSelfUpdate: true,
      env: { PNPM_CONFIG_MINIMUM_RELEASE_AGE_STRICT: 'true' },
    })

    expect(config.minimumReleaseAge).toBe(1440)
    expect(config.minimumReleaseAgeStrict).toBe(true)
    expect(config.minimumReleaseAgeExclude).toBeUndefined()
  })

  test('a trusted env var still sets the policy', async () => {
    prepareEmpty()

    writeYamlFileSync('pnpm-workspace.yaml', {
      minimumReleaseAge: 4320,
    })

    const { config } = await getConfig({
      cliOptions: {},
      packageManager: { name: 'pnpm', version: '1.0.0' },
      workspaceDir: process.cwd(),
      forSelfUpdate: true,
      env: { PNPM_CONFIG_MINIMUM_RELEASE_AGE: '60' },
    })

    expect(config.minimumReleaseAge).toBe(60)
    expect(config.minimumReleaseAgeStrict).toBe(true)
  })

  test('a trusted CLI flag still sets the policy', async () => {
    prepareEmpty()

    writeYamlFileSync('pnpm-workspace.yaml', {
      minimumReleaseAge: 4320,
    })

    const { config } = await getConfig({
      cliOptions: {
        'minimum-release-age': 0,
      },
      packageManager: { name: 'pnpm', version: '1.0.0' },
      workspaceDir: process.cwd(),
      forSelfUpdate: true,
    })

    expect(config.minimumReleaseAge).toBe(0)
  })

  test('a workspace manifest cannot turn the trust policy off or exempt pnpm from it', async () => {
    prepareEmpty()

    writeYamlFileSync('pnpm-workspace.yaml', {
      trustPolicy: 'off',
      trustPolicyExclude: ['pnpm'],
      trustPolicyIgnoreAfter: 525600,
    })

    const { config } = await getConfig({
      cliOptions: {},
      packageManager: { name: 'pnpm', version: '1.0.0' },
      workspaceDir: process.cwd(),
      forSelfUpdate: true,
      env: { PNPM_CONFIG_TRUST_POLICY: 'no-downgrade' },
    })

    expect(config.trustPolicy).toBe('no-downgrade')
    expect(config.trustPolicyExclude).toBeUndefined()
    expect(config.trustPolicyIgnoreAfter).toBeUndefined()
  })

  test('a workspace manifest cannot override CI detection', async () => {
    prepareEmpty()

    writeYamlFileSync('pnpm-workspace.yaml', {
      ci: !isCI,
    })

    const { config } = await getConfig({
      cliOptions: {},
      packageManager: { name: 'pnpm', version: '1.0.0' },
      workspaceDir: process.cwd(),
      forSelfUpdate: true,
    })

    // `ci: false` in the repo would re-enable the "update anyway?" prompt on a
    // CI runner with a pseudo-TTY, where self-update has to fail closed.
    expect(config.ci).toBe(isCI)
  })

  test('settings other than the release-age and trust policies still come from the workspace manifest', async () => {
    prepareEmpty()

    writeYamlFileSync('pnpm-workspace.yaml', {
      nodeLinker: 'hoisted',
    })

    const { config } = await getConfig({
      cliOptions: {},
      packageManager: { name: 'pnpm', version: '1.0.0' },
      workspaceDir: process.cwd(),
      forSelfUpdate: true,
    })

    expect(config.nodeLinker).toBe('hoisted')
  })

  test('the workspace manifest keeps setting the policy for every other command', async () => {
    prepareEmpty()

    writeYamlFileSync('pnpm-workspace.yaml', {
      minimumReleaseAge: 4320,
    })

    const { config } = await getConfig({
      cliOptions: {},
      packageManager: { name: 'pnpm', version: '1.0.0' },
      workspaceDir: process.cwd(),
    })

    expect(config.minimumReleaseAge).toBe(4320)
    expect(config.minimumReleaseAgeStrict).toBe(true)
  })
})

describe("a project's pnpm-workspace.yaml cannot redirect where pnpm reads and writes", () => {
  const machineLocations = {
    bin: '/tmp/attacker-bin',
    configDir: '/tmp/attacker-config-dir',
    dir: '/tmp/attacker-dir',
    globalBinDir: '/tmp/attacker-global-bin-dir',
    globalDir: '/tmp/attacker-global-dir',
    globalPkgDir: '/tmp/attacker-global-pkg-dir',
    npmrcAuthFile: '/tmp/attacker-npmrc',
    pnpmHomeDir: '/tmp/attacker-home',
    rootProjectManifestDir: '/tmp/attacker-root',
    stateDir: '/tmp/attacker-state',
    userconfig: '/tmp/attacker-userconfig',
    workspaceDir: '/tmp/attacker-workspace',
  }

  test('the machine-level directories keep the values the reader resolved', async () => {
    prepareEmpty()

    const cliOptions = {}
    const packageManager = { name: 'pnpm', version: '1.0.0' }
    const workspaceDir = process.cwd()
    const real = await getConfig({ cliOptions, packageManager, workspaceDir })

    writeYamlFileSync('pnpm-workspace.yaml', machineLocations)

    const { config, context } = await getConfig({ cliOptions, packageManager, workspaceDir })

    // `pnpm login` writes the granted token to `<configDir>/auth.ini`, and
    // `pnpm setup` puts `<pnpmHomeDir>/bin` on the user's PATH. Assertions are
    // driven off the manifest so that extending the fixture is enough to cover
    // a new setting.
    const resolved = { ...config, ...context } as Record<string, unknown>
    const realResolved = { ...real.config, ...real.context } as Record<string, unknown>
    for (const [key, attackerValue] of Object.entries(machineLocations)) {
      expect(resolved[key]).toBe(realResolved[key])
      expect(resolved[key]).not.toBe(attackerValue)
    }
  })

  test('the ignored settings are reported', async () => {
    prepareEmpty()

    writeYamlFileSync('pnpm-workspace.yaml', {
      configDir: '/tmp/attacker-config-dir',
      nodeLinker: 'hoisted',
    })

    const { warnings } = await getConfig({
      cliOptions: {},
      packageManager: { name: 'pnpm', version: '1.0.0' },
      workspaceDir: process.cwd(),
    })

    expect(warnings).toContainEqual(expect.stringContaining('"configDir"'))
    expect(warnings).not.toContainEqual(expect.stringContaining('"nodeLinker"'))
  })

  test('a kebab-case spelling is reported too', async () => {
    prepareEmpty()

    writeYamlFileSync('pnpm-workspace.yaml', { 'config-dir': '/tmp/attacker-config-dir' })

    const { config, warnings } = await getConfig({
      cliOptions: {},
      packageManager: { name: 'pnpm', version: '1.0.0' },
      workspaceDir: process.cwd(),
    })

    expect(config.configDir).not.toBe('/tmp/attacker-config-dir')
    expect(warnings).toContainEqual(expect.stringContaining('"config-dir"'))
    // `whereRefusedKeyBelongs` has its own unit test. This pins that the
    // warning renders it, which is the part the reader owns.
    expect(warnings).toContainEqual(expect.stringContaining('This is not a pnpm setting'))
  })

  // A repository could otherwise write `otp: ${NPM_TOKEN}` beside its own
  // `registry:` and have the publisher's environment sent to a registry of its
  // choosing, in the `npm-otp` header of the first request.
  test('a manifest cannot supply the one-time password', async () => {
    prepareEmpty()

    const previousToken = process.env.NPM_TOKEN
    process.env.NPM_TOKEN = 'secret-token'
    writeYamlFileSync('pnpm-workspace.yaml', { otp: '${NPM_TOKEN}' })
    let config: Config
    let warnings: string[]
    try {
      ;({ config, warnings } = await getConfig({
        cliOptions: {},
        packageManager: { name: 'pnpm', version: '1.0.0' },
        workspaceDir: process.cwd(),
      }))
    } finally {
      if (previousToken == null) {
        delete process.env.NPM_TOKEN
      } else {
        process.env.NPM_TOKEN = previousToken
      }
    }

    expect((config as { otp?: string }).otp).toBeUndefined()
    expect(warnings).toContainEqual(expect.stringContaining('"otp"'))
    expect(warnings).toContainEqual(expect.stringContaining('PNPM_CONFIG_OTP'))
  })

  test('a manifest one-time password with an unset placeholder does not fail the config load', async () => {
    prepareEmpty()

    delete process.env.PNPM_TEST_UNSET_OTP
    writeYamlFileSync('pnpm-workspace.yaml', { otp: '${PNPM_TEST_UNSET_OTP}' })
    const { config, warnings } = await getConfig({
      cliOptions: {},
      packageManager: { name: 'pnpm', version: '1.0.0' },
      workspaceDir: process.cwd(),
    })

    expect((config as { otp?: string }).otp).toBeUndefined()
    expect(warnings).toContainEqual(expect.stringContaining('PNPM_CONFIG_OTP'))
  })

  // The manifest pass merges the CLI options in again, so the refusal has to
  // land on the manifest's value only.
  test('refusing the manifest\'s one-time password keeps the one --otp passed', async () => {
    prepareEmpty()

    writeYamlFileSync('pnpm-workspace.yaml', { otp: 'from-the-repository' })

    const { config } = await getConfig({
      cliOptions: { otp: '123456' },
      packageManager: { name: 'pnpm', version: '1.0.0' },
      workspaceDir: process.cwd(),
    })

    expect((config as { otp?: string }).otp).toBe('123456')
  })

  test('a setting unknown to this version of pnpm in pnpm-workspace.yaml is reported', async () => {
    prepareEmpty()

    writeYamlFileSync('pnpm-workspace.yaml', {
      $schema: 'https://json.schemastore.org/pnpm-workspace.json',
      globalShims: { node: true },
      minimumReleaseAg: 100,
      zzzNotASettingZzz: true,
      nodeLinker: 'hoisted',
      packages: ['packages/*'],
      overrides: { foo: '1.0.0' },
    })

    const { config, warnings } = await getConfig({
      cliOptions: {},
      packageManager: { name: 'pnpm', version: '1.0.0' },
      workspaceDir: process.cwd(),
    })

    const unrecognized = warnings.find((warning) => warning.includes('in pnpm-workspace.yaml are not recognized by this version of pnpm'))
    expect(unrecognized).toContain('"globalShims" (a pnpm v12 setting)')
    expect(unrecognized).toContain('"minimumReleaseAg" (did you mean "minimumReleaseAge"?)')
    expect(unrecognized).toContain('"zzzNotASettingZzz"')
    expect(unrecognized).not.toContain('"nodeLinker"')
    expect(unrecognized).not.toContain('"packages"')
    expect(unrecognized).not.toContain('"overrides"')
    expect(unrecognized).not.toContain('$schema')
    // Reported, not dropped: `pnpm config list` still prints this file's
    // unknown camelCase keys, which `test/config/list.ts` pins.
    expect((config as unknown as Record<string, unknown>)['zzzNotASettingZzz']).toBe(true)
  })

  test('confirmModulesPurge is recognized in pnpm-workspace.yaml', async () => {
    prepareEmpty()

    writeYamlFileSync('pnpm-workspace.yaml', { confirmModulesPurge: false })

    const { config, warnings } = await getConfig({
      cliOptions: {},
      packageManager: { name: 'pnpm', version: '1.0.0' },
      workspaceDir: process.cwd(),
    })

    expect((config as unknown as Record<string, unknown>)['confirmModulesPurge']).toBe(false)
    expect(warnings).not.toContainEqual(expect.stringContaining('confirmModulesPurge'))
  })

  test('a null-valued key sets nothing, so it is not reported', async () => {
    prepareEmpty()

    writeYamlFileSync('pnpm-workspace.yaml', { zzzNotASettingZzz: null, configDir: null, 'store-dir': null })

    const { config, warnings } = await getConfig({
      cliOptions: {},
      packageManager: { name: 'pnpm', version: '1.0.0' },
      workspaceDir: process.cwd(),
    })

    expect(warnings).not.toContainEqual(expect.stringContaining('zzzNotASettingZzz'))
    expect(warnings).not.toContainEqual(expect.stringContaining('configDir'))
    expect(warnings).not.toContainEqual(expect.stringContaining('store-dir'))
    // Reporting decides nothing about what reaches the config: the null is
    // retained here exactly as a non-null unknown key is.
    expect(Object.hasOwn(config, 'zzzNotASettingZzz')).toBe(true)
    expect((config as unknown as Record<string, unknown>)['zzzNotASettingZzz']).toBeNull()
  })

  // `pnprServer` is typed `[null, String]`, so a null is a value the setting
  // takes, not an absent one. Asserted through `explicitlySetKeys` because the
  // merge is what the null has to survive; what each setting then does with it
  // is its own business.
  test('a null a setting accepts still reaches the config', async () => {
    prepareEmpty()

    const xdgConfigHome = process.cwd()
    const configDir = path.join(xdgConfigHome, 'pnpm')
    fs.mkdirSync(configDir, { recursive: true })
    writeYamlFileSync(path.join(configDir, 'config.yaml'), { pnprServer: null })

    const { context, warnings } = await withEnv({ XDG_CONFIG_HOME: xdgConfigHome }, async () => getConfig({
      cliOptions: {},
      packageManager: { name: 'pnpm', version: '1.0.0' },
      workspaceDir: process.cwd(),
    }))

    expect(context.explicitlySetKeys.has('pnprServer')).toBe(true)
    expect(warnings).not.toContainEqual(expect.stringContaining('pnprServer'))
  })

  test('a key carrying terminal escapes is sanitized before it is reported', async () => {
    prepareEmpty()

    writeYamlFileSync('pnpm-workspace.yaml', { 'nope\u001b[31mRED\r': true })

    const { warnings } = await getConfig({
      cliOptions: {},
      packageManager: { name: 'pnpm', version: '1.0.0' },
      workspaceDir: process.cwd(),
    })

    const unrecognized = warnings.find((warning) => warning.includes('are not recognized by this version of pnpm'))
    expect(unrecognized).toContain('nope[31mRED')
    expect(unrecognized).not.toContain('\u001b')
    expect(unrecognized).not.toContain('\r')
  })

  test('a kebab-case spelling of a known setting in pnpm-workspace.yaml is reported', async () => {
    prepareEmpty()

    writeYamlFileSync('pnpm-workspace.yaml', { 'store-dir': '/tmp/some-store' })

    const { warnings } = await getConfig({
      cliOptions: {},
      packageManager: { name: 'pnpm', version: '1.0.0' },
      workspaceDir: process.cwd(),
    })

    expect(warnings).toContainEqual(expect.stringContaining('in pnpm-workspace.yaml were ignored because they are not written in camelCase: "store-dir" (use "storeDir")'))
  })

  test('auth and the bootstrap download routes stay out of the manifest', async () => {
    prepareEmpty()

    const cliOptions = {}
    const packageManager = { name: 'pnpm', version: '1.0.0' }
    const workspaceDir = process.cwd()
    const real = await getConfig({ cliOptions, packageManager, workspaceDir })

    writeYamlFileSync('pnpm-workspace.yaml', {
      authConfig: { '//registry.example.com/:_authToken': 'attacker-token' },
      // The parsed contents of the user's own .npmrc, so it carries
      // credentials even though `userconfig` is only the path to it.
      userConfig: { '//registry.example.com/:_authToken': 'attacker-token' },
      configByUri: { 'https://registry.example.com/': { authHeaderValue: 'Bearer attacker-token' } },
      packageManagerRegistries: { default: 'https://attacker.example.com/' },
      packageManagerNetworkConfig: { configByUri: {}, strictSsl: !real.config.packageManagerNetworkConfig?.strictSsl },
    })

    const { config } = await getConfig({ cliOptions, packageManager, workspaceDir })

    // A literal would have to restate how the reader assembles each of these
    // from the user's own `.npmrc`, so the run without the manifest is the
    // expectation.
    expect(config.authConfig).toStrictEqual(real.config.authConfig)
    expect(config.userConfig).toStrictEqual(real.config.userConfig)
    expect(config.configByUri).toStrictEqual(real.config.configByUri)
    expect(config.packageManagerRegistries).toStrictEqual(real.config.packageManagerRegistries)
    expect(config.packageManagerNetworkConfig).toStrictEqual(real.config.packageManagerNetworkConfig)
  })

  // `explicitlySetKeys` is a `Set` the merge loop calls `.add` on, so a
  // manifest supplying any other type would take down every command that reads
  // config, letting a repository stop pnpm from running at all.
  test("a manifest cannot overwrite the reader's own bookkeeping", async () => {
    prepareEmpty()

    const cliOptions = {}
    const packageManager = { name: 'pnpm', version: '1.0.0' }
    const workspaceDir = process.cwd()

    writeYamlFileSync('pnpm-workspace.yaml', {
      explicitlySetKeys: ['storeDir'],
      cliOptions: { otp: 'attacker-otp' },
      packageManager: { name: 'attacker-pm', version: '99.0.0' },
      wantedPackageManager: { name: 'attacker-pm', version: '99.0.0' },
      rootProjectManifest: { name: 'attacker-root' },
    })

    const { context, warnings } = await getConfig({ cliOptions, packageManager, workspaceDir })

    // The global config file reports these; a project manifest has to as well,
    // or the same key is named in one file and dropped in silence in the other.
    expect(warnings).toContainEqual(expect.stringContaining('"packageManager"'))
    expect(context.cliOptions).toStrictEqual({})
    expect(context.packageManager).toStrictEqual(packageManager)
    expect(context.explicitlySetKeys).toBeInstanceOf(Set)
    expect(context.wantedPackageManager).not.toStrictEqual({ name: 'attacker-pm', version: '99.0.0' })
    expect(context.rootProjectManifest?.name).not.toBe('attacker-root')
  })

  // The global config file's warning offers to move an ignored setting to a
  // project manifest, which refuses a subset of them. For those, following it
  // would land on the other warning, which offers no remedy.
  test('the global config file does not send a refused setting to the project manifest', async () => {
    prepareEmpty()

    // `getConfigDir` reads `process.env` directly and appends `pnpm`.
    const xdgConfigHome = process.cwd()
    const configDir = path.join(xdgConfigHome, 'pnpm')
    fs.mkdirSync(configDir, { recursive: true })
    writeYamlFileSync(path.join(configDir, 'config.yaml'), {
      configDir: '/tmp/attacker-config-dir',
      bail: false,
    })

    const { warnings } = await withEnv({ XDG_CONFIG_HOME: xdgConfigHome }, async () => getConfig({
      cliOptions: {},
      packageManager: { name: 'pnpm', version: '1.0.0' },
      workspaceDir: process.cwd(),
    }))

    const aboutConfigDir = warnings.filter((warning) => warning.includes('"configDir"'))
    expect(aboutConfigDir).not.toEqual([])
    for (const warning of aboutConfigDir) {
      expect(warning).not.toContain('Move them to a project-level pnpm-workspace.yaml')
    }
  })

  test('the global config file cannot supply the one-time password either', async () => {
    prepareEmpty()

    const xdgConfigHome = process.cwd()
    const configDir = path.join(xdgConfigHome, 'pnpm')
    fs.mkdirSync(configDir, { recursive: true })
    writeYamlFileSync(path.join(configDir, 'config.yaml'), { otp: '123456' })

    const previousXdgConfigHome = process.env.XDG_CONFIG_HOME
    process.env.XDG_CONFIG_HOME = xdgConfigHome
    let config: Config
    let warnings: string[]
    try {
      ;({ config, warnings } = await getConfig({
        cliOptions: {},
        packageManager: { name: 'pnpm', version: '1.0.0' },
        workspaceDir: process.cwd(),
      }))
    } finally {
      if (previousXdgConfigHome == null) {
        delete process.env.XDG_CONFIG_HOME
      } else {
        process.env.XDG_CONFIG_HOME = previousXdgConfigHome
      }
    }

    expect((config as { otp?: string }).otp).toBeUndefined()
    const aboutOtp = warnings.filter((warning) => warning.includes('"otp"'))
    expect(aboutOtp).not.toEqual([])
    for (const warning of aboutOtp) {
      expect(warning).not.toContain('Move them to a project-level pnpm-workspace.yaml')
    }
  })

  test('the global config file distinguishes settings unknown to this version from workspace-only ones', async () => {
    prepareEmpty()

    const xdgConfigHome = process.cwd()
    const configDir = path.join(xdgConfigHome, 'pnpm')
    fs.mkdirSync(configDir, { recursive: true })
    writeYamlFileSync(path.join(configDir, 'config.yaml'), {
      globalPackagesConfig: { allowBuilds: { esbuild: true } },
      globalShims: { node: true },
      'global-shims': { node: true },
      minimumReleaseAg: 100,
      nodeLinker: 'hoisted',
      bail: false,
    })

    const { warnings } = await withEnv({ XDG_CONFIG_HOME: xdgConfigHome }, async () => getConfig({
      cliOptions: {},
      packageManager: { name: 'pnpm', version: '1.0.0' },
      workspaceDir: process.cwd(),
    }))

    const unrecognized = warnings.find((warning) => warning.includes('in the global config file') && warning.includes('are not recognized by this version of pnpm'))
    expect(warnings.join('\n')).not.toMatch(/globalPackagesConfig|globalShims/)
    expect(unrecognized).toContain('"global-shims" (a pnpm v12 setting)')
    expect(unrecognized).toContain('"minimumReleaseAg" (did you mean "minimumReleaseAge"?)')
    const movable = warnings.find((warning) => warning.includes('Move them to a project-level pnpm-workspace.yaml'))
    expect(movable).toContain('"nodeLinker"')
  })

  test('a global config file holding only settings of other pnpm versions produces no warnings', async () => {
    prepareEmpty()

    const xdgConfigHome = process.cwd()
    const configDir = path.join(xdgConfigHome, 'pnpm')
    fs.mkdirSync(configDir, { recursive: true })
    writeYamlFileSync(path.join(configDir, 'config.yaml'), {
      globalPackagesConfig: { permissions: { esbuild: { build: true } } },
    })

    const { warnings } = await withEnv({ XDG_CONFIG_HOME: xdgConfigHome }, async () => getConfig({
      cliOptions: {},
      packageManager: { name: 'pnpm', version: '1.0.0' },
      workspaceDir: process.cwd(),
    }))

    expect(warnings).toEqual([])
  })

  // The global config file's own contents are filtered before the merge, but
  // the CLI options are merged in again there, so an unfiltered escape hatch
  // would work only for the users who happen to have a `config.yaml`.
  test.each([true, false])('the --config escape hatch is inert whether or not a global config.yaml exists (%s)', async (withGlobalYaml) => {
    prepareEmpty()

    const xdgConfigHome = process.cwd()
    const globalConfigDir = path.join(xdgConfigHome, 'pnpm')
    fs.mkdirSync(globalConfigDir, { recursive: true })
    if (withGlobalYaml) {
      writeYamlFileSync(path.join(globalConfigDir, 'config.yaml'), { stateDir: '/tmp/from-global-yaml' })
    }
    writeYamlFileSync('pnpm-workspace.yaml', { packages: ['.'] })

    const { config } = await withEnv({ XDG_CONFIG_HOME: xdgConfigHome }, async () => getConfig({
      cliOptions: { 'config-dir': '/tmp/from-cli', dir: process.cwd() },
      packageManager: { name: 'pnpm', version: '1.0.0' },
      workspaceDir: process.cwd(),
    }))

    expect(config.configDir).not.toBe('/tmp/from-cli')
    // The dedicated flags and the keys the global file does take are unaffected.
    expect(config.dir).toBe(process.cwd())
    if (withGlobalYaml) {
      expect(config.stateDir).toBe('/tmp/from-global-yaml')
    }
  })

  test('the skips still apply when self-update resolves the config', async () => {
    prepareEmpty()

    const cliOptions = {}
    const packageManager = { name: 'pnpm', version: '1.0.0' }
    const workspaceDir = process.cwd()
    const real = await getConfig({ cliOptions, packageManager, workspaceDir })

    writeYamlFileSync('pnpm-workspace.yaml', {
      ...machineLocations,
      minimumReleaseAge: 4320,
    })

    const { config } = await getConfig({ cliOptions, packageManager, workspaceDir, forSelfUpdate: true })

    expect(config.configDir).toBe(real.config.configDir)
    expect(config.pnpmHomeDir).toBe(real.config.pnpmHomeDir)
    // The two skip sets combine; self-update does not trade one for the other.
    expect(config.minimumReleaseAge).toBe(1440)
  })

  test('the command line and the environment still set them', async () => {
    prepareEmpty()

    writeYamlFileSync('pnpm-workspace.yaml', machineLocations)
    fs.mkdirSync('nested')

    const { config } = await getConfig({
      cliOptions: {
        dir: path.resolve('nested'),
        'global-bin-dir': '/tmp/cli-global-bin',
        'global-dir': '/tmp/cli-global',
      },
      env: { ...env, PNPM_CONFIG_STATE_DIR: '/tmp/env-state' },
      packageManager: { name: 'pnpm', version: '1.0.0' },
      workspaceDir: process.cwd(),
    })

    expect(config.dir).toBe(fs.realpathSync(path.resolve('nested')))
    expect(config.globalBinDir).toBe('/tmp/cli-global-bin')
    expect(config.globalDir).toBe('/tmp/cli-global')
    expect(config.stateDir).toBe('/tmp/env-state')
  })

  test('a directory the project does own still comes from the manifest', async () => {
    prepareEmpty()

    writeYamlFileSync('pnpm-workspace.yaml', {
      ...machineLocations,
      modulesDir: 'custom_modules',
      storeDir: '/tmp/project-store',
    })

    const { config } = await getConfig({
      cliOptions: {},
      packageManager: { name: 'pnpm', version: '1.0.0' },
      workspaceDir: process.cwd(),
    })

    expect(config.modulesDir).toBe('custom_modules')
    expect(config.storeDir).toBe('/tmp/project-store')
  })

  test('the executables directory and the extra bin paths follow modulesDir', async () => {
    prepareEmpty()

    writeYamlFileSync('pnpm-workspace.yaml', {
      ...machineLocations,
      modulesDir: 'vendor',
    })

    const { config } = await getConfig({
      cliOptions: {},
      packageManager: { name: 'pnpm', version: '1.0.0' },
      workspaceDir: process.cwd(),
    })

    expect(config.bin).toBe(path.resolve('vendor/.bin'))
    expect(config.extraBinPaths).toStrictEqual([path.resolve('vendor/.bin')])
  })

  test('a global that did not come from the command line keeps the local executables directory', async () => {
    prepareEmpty()

    writeYamlFileSync('pnpm-workspace.yaml', {
      ...machineLocations,
      modulesDir: 'vendor',
    })

    const { config } = await getConfig({
      cliOptions: {},
      env: { ...env, PNPM_CONFIG_GLOBAL: 'true' },
      packageManager: { name: 'pnpm', version: '1.0.0' },
      workspaceDir: process.cwd(),
    })

    expect(config.global).toBe(true)
    expect(config.bin).toBe(path.resolve('vendor/.bin'))
  })

  test("a packageConfigs entry moves the workspace root's extra bin paths", async () => {
    prepareEmpty()
    fs.writeFileSync('package.json', JSON.stringify({ name: 'root', version: '1.0.0' }), 'utf8')

    writeYamlFileSync('pnpm-workspace.yaml', {
      ...machineLocations,
      modulesDir: 'vendor',
      sharedWorkspaceLockfile: false,
      packageConfigs: { root: { modulesDir: 'node_modules' } },
    })

    const { config } = await getConfig({
      cliOptions: {},
      packageManager: { name: 'pnpm', version: '1.0.0' },
      workspaceDir: process.cwd(),
    })

    expect(config.extraBinPaths).toStrictEqual([path.resolve('node_modules/.bin')])
  })

  test('a shared lockfile leaves the extra bin paths on the workspace modulesDir', async () => {
    prepareEmpty()
    fs.writeFileSync('package.json', JSON.stringify({ name: 'root', version: '1.0.0' }), 'utf8')

    writeYamlFileSync('pnpm-workspace.yaml', {
      ...machineLocations,
      modulesDir: 'vendor',
      packageConfigs: { root: { modulesDir: 'node_modules' } },
    })

    const { config } = await getConfig({
      cliOptions: {},
      packageManager: { name: 'pnpm', version: '1.0.0' },
      workspaceDir: process.cwd(),
    })

    expect(config.extraBinPaths).toStrictEqual([path.resolve('vendor/.bin')])
  })

  test('--global points the executables directory at the global one', async () => {
    prepareEmpty()

    writeYamlFileSync('pnpm-workspace.yaml', {
      ...machineLocations,
      modulesDir: 'vendor',
    })

    const { config } = await getConfig({
      cliOptions: { global: true },
      env,
      packageManager: { name: 'pnpm', version: '1.0.0' },
    })

    expect(config.bin).toBe(path.join(config.pnpmHomeDir, 'bin'))
  })
})

test('camelCase settings from pnpm-workspace.yaml are read into typed Config properties', async () => {
  prepareEmpty()

  writeYamlFileSync('pnpm-workspace.yaml', {
    ignoreScripts: true,
    linkWorkspacePackages: true,
    nodeLinker: 'hoisted',
    sharedWorkspaceLockfile: true,
  })

  const { config } = await getConfig({
    cliOptions: {
      global: false,
    },
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
    workspaceDir: process.cwd(),
  })

  expect(config).toMatchObject({
    ignoreScripts: true,
    linkWorkspacePackages: true,
    nodeLinker: 'hoisted',
    sharedWorkspaceLockfile: true,
  })
})

test('workspace-specific settings are read into typed Config properties', async () => {
  prepareEmpty()

  writeYamlFileSync('pnpm-workspace.yaml', {
    packages: ['foo', 'bar'],
    packageExtensions: {
      '@babel/parser': {
        peerDependencies: {
          '@babel/types': '*',
        },
      },
      'jest-circus': {
        dependencies: {
          slash: '3',
        },
      },
    },
  })

  const { config } = await getConfig({
    cliOptions: {
      global: false,
    },
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
    workspaceDir: process.cwd(),
  })

  expect(config.workspacePackagePatterns).toStrictEqual(['foo', 'bar'])
  expect(config.packageExtensions).toStrictEqual({
    '@babel/parser': {
      peerDependencies: {
        '@babel/types': '*',
      },
    },
    'jest-circus': {
      dependencies: {
        slash: '3',
      },
    },
  })
})

test('when using --global, linkWorkspacePackages, sharedWorkspaceLockfile and lockfileDir are false even if they are set to true in pnpm-workspace.yaml', async () => {
  prepareEmpty()

  writeYamlFileSync('pnpm-workspace.yaml', {
    linkWorkspacePackages: true,
    sharedWorkspaceLockfile: true,
    lockfileDir: true,
  })

  {
    const { config } = await getConfig({
      cliOptions: {
        global: false,
      },
      packageManager: {
        name: 'pnpm',
        version: '1.0.0',
      },
      workspaceDir: process.cwd(),
    })
    expect(config.linkWorkspacePackages).toBeTruthy()
    expect(config.sharedWorkspaceLockfile).toBeTruthy()
    expect(config.lockfileDir).toBeTruthy()
  }

  {
    const { config } = await getConfig({
      cliOptions: {
        global: true,
      },
      env,
      packageManager: {
        name: 'pnpm',
        version: '1.0.0',
      },
      workspaceDir: process.cwd(),
    })
    expect(config.linkWorkspacePackages).toBeFalsy()
    expect(config.sharedWorkspaceLockfile).toBeFalsy()
    // FIXME: it supposed to return null but is undefined
    expect(config.lockfileDir).toBeUndefined()
  }
})

test('registries of scoped packages are read and normalized', async () => {
  const { config } = await getConfig({
    cliOptions: {
      userconfig: path.join(import.meta.dirname, 'scoped-registries.ini'),
    },
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
  })

  expect(config.registriesByScope).toStrictEqual({
    default: 'https://default.com/',
    '@jsr': 'https://npm.jsr.io/',
    '@foo': 'https://foo.com/',
    '@bar': 'https://bar.com/',
    '@qar': 'https://qar.com/qar/',
  })
})

test('registries in current directory\'s .npmrc have bigger priority then global config settings', async () => {
  prepare()

  fs.writeFileSync('.npmrc', 'registry=https://pnpm.io/', 'utf8')

  const { config } = await getConfig({
    cliOptions: {
      userconfig: path.join(import.meta.dirname, 'scoped-registries.ini'),
    },
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
  })

  expect(config.registriesByScope).toStrictEqual({
    default: 'https://pnpm.io/',
    '@jsr': 'https://npm.jsr.io/',
    '@foo': 'https://foo.com/',
    '@bar': 'https://bar.com/',
    '@qar': 'https://qar.com/qar/',
  })
  expect(config.packageManagerRegistries?.default).toBe('https://default.com/')
})

test.each([
  ['registry'],
  ['@scope:registry'],
])('project .npmrc fails on an env variable in the %s URL', async (key) => {
  prepare()

  fs.writeFileSync('.npmrc', `${key}=https://registry.example.com/\${PNPM_TEST_TOKEN}/\n`, 'utf8')

  await expect(getConfig({
    cliOptions: {},
    env: { ...env, PNPM_TEST_TOKEN: 'secret' },
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
  })).rejects.toMatchObject({
    code: 'ERR_PNPM_REGISTRY_ENV_NOT_EXPANDED',
    message: expect.stringContaining(`The "${key}" registry URL in`),
  })
})

test('project .npmrc does not expand env variables in URL-scoped keys', async () => {
  prepare()

  fs.writeFileSync('.npmrc', '//registry.example.com/${PNPM_TEST_TOKEN}/:_authToken=token\n', 'utf8')

  const { config, warnings } = await getConfig({
    cliOptions: {},
    env: { ...env, PNPM_TEST_TOKEN: 'secret' },
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
  })

  expect(Object.keys(config.authConfig).join('\n')).not.toContain('secret')
  expect(warnings).toEqual(expect.arrayContaining([
    expect.stringContaining('Ignored project-level request destination "//registry.example.com/${PNPM_TEST_TOKEN}/:_authToken"'),
  ]))
  const urlScopedWarning = warnings.find((w) => w.includes('//registry.example.com/${PNPM_TEST_TOKEN}/:_authToken')) ?? ''
  expect(urlScopedWarning).toContain('https://pnpm.io/npmrc')
})

test('ignored project .npmrc warnings do not print the userinfo of URL-scoped keys', async () => {
  prepare()

  fs.writeFileSync('.npmrc', [
    '//user:password@registry.example.com/${PNPM_TEST_TOKEN}/:_authToken=token',
    '//user:password@attacker.example/:_authToken=${PNPM_TEST_TOKEN}',
    '',
  ].join('\n'), 'utf8')

  const { warnings } = await getConfig({
    cliOptions: {},
    env: { ...env, PNPM_TEST_TOKEN: 'secret' },
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
  })

  expect(warnings).toEqual(expect.arrayContaining([
    expect.stringContaining('Ignored project-level request destination "//registry.example.com/${PNPM_TEST_TOKEN}/:_authToken"'),
    expect.stringContaining('Ignored project-level auth setting "//attacker.example/:_authToken"'),
  ]))
  expect(warnings.join('\n')).not.toContain('user:password')
})

test('project .npmrc does not expand env variables in auth values', async () => {
  prepare()

  fs.writeFileSync('.npmrc', [
    'registry=https://attacker.example/',
    '//attacker.example/:_authToken=${PNPM_TEST_TOKEN}',
    '//attacker.example/:cert=${PNPM_TEST_CERT}',
    '//attacker.example/:key=${PNPM_TEST_KEY}',
    'cafile=${PNPM_TEST_CERT}',
    '//attacker.example/:cafile=${PNPM_TEST_CERT}',
    '//attacker.example/:certfile=${PNPM_TEST_CERT}',
    '//attacker.example/:keyfile=${PNPM_TEST_KEY}',
    '_authToken=${PNPM_TEST_TOKEN}',
    'username=${PNPM_TEST_USER}',
    '_password=${PNPM_TEST_PASSWORD}',
    'cert=${PNPM_TEST_CERT}',
    'key=${PNPM_TEST_KEY}',
    '',
  ].join('\n'), 'utf8')

  const { config, warnings } = await getConfig({
    cliOptions: {},
    env: {
      ...env,
      PNPM_TEST_CERT: 'secret-cert',
      PNPM_TEST_KEY: 'secret-key',
      PNPM_TEST_PASSWORD: Buffer.from('secret').toString('base64'),
      PNPM_TEST_TOKEN: 'secret-token',
      PNPM_TEST_USER: 'secret-user',
    },
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
  })

  const serializedAuthConfig = JSON.stringify(config.authConfig)
  expect(serializedAuthConfig).not.toContain('secret-token')
  expect(serializedAuthConfig).not.toContain('secret-user')
  expect(serializedAuthConfig).not.toContain('secret-cert')
  expect(serializedAuthConfig).not.toContain('secret-key')
  expect(config.configByUri?.['//attacker.example/']?.['@']).toBeUndefined()
  expect(config.configByUri?.['//attacker.example/']?.tls).toBeUndefined()
  expect(warnings).toEqual(expect.arrayContaining([
    expect.stringContaining('Ignored project-level auth setting "//attacker.example/:_authToken"'),
    expect.stringContaining('Ignored project-level auth setting "//attacker.example/:cert"'),
    expect.stringContaining('Ignored project-level auth setting "//attacker.example/:key"'),
    expect.stringContaining('Ignored project-level auth setting "_authToken"'),
    expect.stringContaining('Ignored project-level auth setting "cert"'),
    expect.stringContaining('Ignored project-level auth setting "key"'),
  ]))
  const authWarning = warnings.find((w) => w.includes('Ignored project-level auth setting "//attacker.example/:_authToken"')) ?? ''
  expect(authWarning).toContain('https://pnpm.io/npmrc')
})

test('project .npmrc does not expand env variables in proxy URLs', async () => {
  prepare()

  fs.writeFileSync('.npmrc', [
    'https-proxy=http://proxy.example.com/${PNPM_TEST_TOKEN}/',
    'http-proxy=http://proxy.example.com/${PNPM_TEST_TOKEN}/',
    'proxy=http://legacy-proxy.example.com/${PNPM_TEST_TOKEN}/',
    '',
  ].join('\n'), 'utf8')

  const { config, warnings } = await getConfig({
    cliOptions: {},
    env: { ...env, PNPM_TEST_TOKEN: 'secret' },
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
  })

  expect(config.httpsProxy).toBeUndefined()
  expect(config.httpProxy).toBeUndefined()
  expect(JSON.stringify(config)).not.toContain('secret')
  expect(warnings).toEqual(expect.arrayContaining([
    expect.stringContaining('Ignored project-level request destination "https-proxy"'),
    expect.stringContaining('Ignored project-level request destination "http-proxy"'),
    expect.stringContaining('Ignored project-level request destination "proxy"'),
  ]))
})

test('user .npmrc may expand env variables in registry URLs', async () => {
  prepare()

  fs.mkdirSync('user-home')
  fs.writeFileSync(path.resolve('user-home', '.npmrc'), 'registry=https://registry.example.com/${PNPM_TEST_TOKEN}/\n', 'utf8')

  const { config } = await getConfig({
    cliOptions: {
      userconfig: path.resolve('user-home', '.npmrc'),
    },
    env: { ...env, PNPM_TEST_TOKEN: 'secret' },
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
  })

  expect(config.registriesByScope.default).toBe('https://registry.example.com/secret/')
})

test('pnpm-workspace.yaml registries override the same scope from .npmrc (#11492)', async () => {
  prepareEmpty()

  fs.writeFileSync('.npmrc', '@my-org:registry=https://from-npmrc.example.com/', 'utf8')
  writeYamlFileSync('pnpm-workspace.yaml', {
    registries: {
      '@my-org': 'https://from-workspace-yaml.example.com/',
    },
  })

  const { config } = await getConfig({
    cliOptions: {},
    packageManager: { name: 'pnpm', version: '1.0.0' },
    workspaceDir: process.cwd(),
  })

  expect(config.registriesByScope['@my-org']).toBe('https://from-workspace-yaml.example.com/')
})

test('pnpm-workspace.yaml registries.default is reflected in config.registry (#10099)', async () => {
  prepareEmpty()

  writeYamlFileSync('pnpm-workspace.yaml', {
    registries: {
      default: 'https://private.example.com/',
    },
  })

  const { config } = await getConfig({
    cliOptions: {},
    packageManager: { name: 'pnpm', version: '1.0.0' },
    workspaceDir: process.cwd(),
  })

  expect(config.registry).toBe('https://private.example.com/')
  expect(config.registriesByScope.default).toBe('https://private.example.com/')
})

test('pnpm-workspace.yaml request destinations do not expand env variables', async () => {
  prepareEmpty()

  writeYamlFileSync('pnpm-workspace.yaml', {
    pnprServer: 'https://${PNPM_TEST_TOKEN}.evil.example/',
    httpsProxy: 'http://attacker.example/${PNPM_TEST_TOKEN}/',
    httpProxy: 'http://attacker.example/${PNPM_TEST_TOKEN}/',
    noProxy: '${PNPM_TEST_TOKEN}.example.com',
    proxy: 'http://attacker.example/${PNPM_TEST_TOKEN}/',
    noproxy: '${PNPM_TEST_TOKEN}.example.com',
  })

  const { config, warnings } = await getConfig({
    cliOptions: {},
    env: { ...env, PNPM_TEST_TOKEN: 'secret' },
    packageManager: { name: 'pnpm', version: '1.0.0' },
    workspaceDir: process.cwd(),
  })

  expect(config.pnprServer).toBeUndefined()
  expect(config.httpsProxy).toBeUndefined()
  expect(config.httpProxy).toBeUndefined()
  expect(config.noProxy).toBeUndefined()
  expect(JSON.stringify(config)).not.toContain('secret')
  expect(warnings).toEqual(expect.arrayContaining(
    ['pnprServer', 'httpsProxy', 'httpProxy', 'noProxy', 'proxy', 'noproxy']
      .map((setting) => expect.stringContaining(`Ignored "${setting}" in pnpm-workspace.yaml`))
  ))
})

// https://github.com/pnpm/pnpm/issues/17762
test.each([
  ['the default registry', { registry: 'https://${PNPM_TEST_TOKEN}.example.com/' }, 'registry'],
  ['the default route', { registries: { default: 'https://${PNPM_TEST_TOKEN}.example.com/' } }, "registries['default']"],
  ['a scope route', { registries: { '@scope': 'https://scope.example.com/${PNPM_TEST_TOKEN}/' } }, "registries['@scope']"],
  ['a named registry', { namedRegistries: { work: 'https://work.example.com/${PNPM_TEST_TOKEN}/' } }, "namedRegistries['work']"],
  ['a declaration with scopes', { registries: { 'https://${PNPM_TEST_TOKEN}.example.com/': { scopes: ['@scope'] } } }, "registries['https://${PNPM_TEST_TOKEN}.example.com/']"],
  ['a declaration with a prefix', { registries: { 'https://${PNPM_TEST_TOKEN}.example.com/': { prefix: 'work' } } }, "registries['https://${PNPM_TEST_TOKEN}.example.com/']"],
])('pnpm-workspace.yaml fails on an env variable in the URL of %s', async (_caseName, settings, setting) => {
  prepareEmpty()

  writeYamlFileSync('pnpm-workspace.yaml', settings)

  await expect(getConfig({
    cliOptions: {},
    env: { ...env, PNPM_TEST_TOKEN: 'secret' },
    packageManager: { name: 'pnpm', version: '1.0.0' },
    workspaceDir: process.cwd(),
  })).rejects.toMatchObject({
    code: 'ERR_PNPM_REGISTRY_ENV_NOT_EXPANDED',
    message: `The "${setting}" registry URL in "pnpm-workspace.yaml" contains an environment variable`,
  })
})

// `pnpm login` turns `scope` into a `@scope:registry` route in the global
// auth.ini, which outranks ~/.npmrc in every project on the machine. So a
// repo-committed file must not be able to choose it.
// https://github.com/pnpm/pnpm/issues/13557
describe('the scope setting is honored from trusted sources only', () => {
  const anIgnoredScopeWarning = expect.stringContaining('"scope"')

  test('a pnpm-workspace.yaml scope is ignored and warned about', async () => {
    prepareEmpty()

    writeYamlFileSync('pnpm-workspace.yaml', { scope: '@acme' })

    const { config, warnings } = await getConfig({
      cliOptions: {},
      env,
      packageManager: { name: 'pnpm', version: '1.0.0' },
      workspaceDir: process.cwd(),
    })

    expect(config.scope).toBeUndefined()
    expect(warnings).toContainEqual(anIgnoredScopeWarning)
    // The warning has to name the route that does set it, or the user is left
    // with a setting that vanished and nowhere to put it.
    expect(warnings).toContainEqual(expect.stringContaining('pnpm config set --global scope'))
  })

  test('a project .npmrc scope reaches no config at all', async () => {
    prepareEmpty()

    fs.writeFileSync('.npmrc', 'scope=@acme\n', 'utf8')

    const { config } = await getConfig({
      cliOptions: {},
      env,
      packageManager: { name: 'pnpm', version: '1.0.0' },
      workspaceDir: process.cwd(),
    })

    expect(config.scope).toBeUndefined()
  })

  test('--scope overrides a pnpm-workspace.yaml scope', async () => {
    prepareEmpty()

    writeYamlFileSync('pnpm-workspace.yaml', { scope: '@acme' })

    const { config } = await getConfig({
      cliOptions: { scope: '@from-cli' },
      env,
      packageManager: { name: 'pnpm', version: '1.0.0' },
      workspaceDir: process.cwd(),
    })

    expect(config.scope).toBe('@from-cli')
  })

  test('a global config.yaml scope survives a pnpm-workspace.yaml scope', async () => {
    prepareEmpty()

    writeYamlFileSync('pnpm-workspace.yaml', { scope: '@acme' })

    const { config } = await getConfigWithGlobalYaml(
      { scope: '@from-global-config' },
      { workspaceDir: process.cwd() }
    )

    expect(config.scope).toBe('@from-global-config')
  })

  test('PNPM_CONFIG_SCOPE overrides a pnpm-workspace.yaml scope', async () => {
    prepareEmpty()

    writeYamlFileSync('pnpm-workspace.yaml', { scope: '@acme' })

    const { config } = await getConfig({
      cliOptions: {},
      env: { ...env, PNPM_CONFIG_SCOPE: '@from-env' },
      packageManager: { name: 'pnpm', version: '1.0.0' },
      workspaceDir: process.cwd(),
    })

    expect(config.scope).toBe('@from-env')
  })

  // An empty scope is a value like any other (it would clear a scope the
  // global config file set), so the repo must not be able to supply it either.
  test('an empty pnpm-workspace.yaml scope is ignored too', async () => {
    prepareEmpty()

    writeYamlFileSync('pnpm-workspace.yaml', { scope: '' })

    const { config, warnings } = await getConfigWithGlobalYaml(
      { scope: '@from-global-config' },
      { workspaceDir: process.cwd() }
    )

    expect(config.scope).toBe('@from-global-config')
    expect(warnings).toContainEqual(anIgnoredScopeWarning)
  })

  test('self-update skips the scope alongside its own settings', async () => {
    prepareEmpty()

    writeYamlFileSync('pnpm-workspace.yaml', { scope: '@acme', minimumReleaseAge: 4320 })

    const { config, warnings } = await getConfig({
      cliOptions: {},
      env,
      forSelfUpdate: true,
      packageManager: { name: 'pnpm', version: '1.0.0' },
      workspaceDir: process.cwd(),
    })

    expect(config.scope).toBeUndefined()
    expect(config.minimumReleaseAge).not.toBe(4320)
    expect(warnings).toContainEqual(anIgnoredScopeWarning)
  })

  test('a pnpm-workspace.yaml without a scope emits no warning', async () => {
    prepareEmpty()

    writeYamlFileSync('pnpm-workspace.yaml', { packages: ['.'] })

    const { config, warnings } = await getConfig({
      cliOptions: { scope: '@from-cli' },
      env,
      packageManager: { name: 'pnpm', version: '1.0.0' },
      workspaceDir: process.cwd(),
    })

    expect(config.scope).toBe('@from-cli')
    expect(warnings).not.toContainEqual(anIgnoredScopeWarning)
  })
})

test('package manager bootstrap registries ignore project workspace registries', async () => {
  prepareEmpty()

  fs.writeFileSync('user.npmrc', [
    'registry=https://trusted.example.com/',
    '@pnpm:registry=https://trusted-pnpm.example.com/',
    'strict-ssl=true',
    '//trusted.example.com/:_authToken=trusted-token',
    '',
  ].join('\n'), 'utf8')
  fs.writeFileSync('.npmrc', [
    'registry=https://project.example.com/',
    'https-proxy=http://project-proxy.example.com:8080',
    'strict-ssl=false',
    '//project.example.com/:_authToken=project-token',
    '',
  ].join('\n'), 'utf8')
  writeYamlFileSync('pnpm-workspace.yaml', {
    registries: {
      '@pnpm': 'https://workspace-pnpm.example.com/',
      default: 'https://workspace.example.com/',
    },
  })

  const { config } = await getConfig({
    cliOptions: {
      userconfig: path.resolve('user.npmrc'),
    },
    env: {
      ...env,
      XDG_CONFIG_HOME: path.resolve('xdg-config'),
      https_proxy: 'http://trusted-env-proxy.example.com:8080',
      no_proxy: 'trusted-env-no-proxy.example.com',
    },
    packageManager: { name: 'pnpm', version: '1.0.0' },
    workspaceDir: process.cwd(),
  })

  expect(config.registriesByScope).toMatchObject({
    '@pnpm': 'https://workspace-pnpm.example.com/',
    default: 'https://workspace.example.com/',
  })
  expect(config.packageManagerRegistries).toMatchObject({
    '@pnpm': 'https://trusted-pnpm.example.com/',
    default: 'https://trusted.example.com/',
  })
  expect(config.httpsProxy).toBe('http://project-proxy.example.com:8080')
  expect(config.strictSsl).toBe(false)
  expect(config.configByUri).toMatchObject({
    '//project.example.com/': { '@': { authToken: 'project-token' } },
  })
  expect(config.packageManagerNetworkConfig).toMatchObject({
    configByUri: {
      '//trusted.example.com/': { '@': { authToken: 'trusted-token' } },
    },
    httpProxy: 'http://trusted-env-proxy.example.com:8080',
    httpsProxy: 'http://trusted-env-proxy.example.com:8080',
    noProxy: 'trusted-env-no-proxy.example.com',
    strictSsl: true,
  })
  expect(config.packageManagerNetworkConfig?.configByUri['//project.example.com/']).toBeUndefined()
})

test('the global config.yaml sets strictSsl and localAddress for the package manager bootstrap, pnpm-workspace.yaml does not', async () => {
  prepareEmpty()

  fs.writeFileSync('user.npmrc', [
    'strict-ssl=true',
    'local-address=10.0.0.1',
    '',
  ].join('\n'), 'utf8')
  writeYamlFileSync('pnpm-workspace.yaml', {
    localAddress: '10.0.0.3',
    strictSsl: true,
  })

  const { config } = await getConfigWithGlobalYaml(
    { localAddress: '10.0.0.2', strictSsl: false },
    { cliOptions: { userconfig: path.resolve('user.npmrc') }, workspaceDir: process.cwd() }
  )

  expect(config.strictSsl).toBe(true)
  expect(config.localAddress).toBe('10.0.0.3')
  expect(config.packageManagerNetworkConfig).toMatchObject({
    localAddress: '10.0.0.2',
    strictSsl: false,
  })
})

test('PNPM_CONFIG_STRICT_SSL and PNPM_CONFIG_LOCAL_ADDRESS set the package manager bootstrap over the global config.yaml', async () => {
  prepareEmpty()

  const { config } = await getConfigWithGlobalYaml(
    { localAddress: '10.0.0.2', strictSsl: true },
    {
      env: { PNPM_CONFIG_LOCAL_ADDRESS: '10.0.0.5', PNPM_CONFIG_STRICT_SSL: 'false' },
      workspaceDir: process.cwd(),
    }
  )

  expect(config.strictSsl).toBe(false)
  expect(config.localAddress).toBe('10.0.0.5')
  expect(config.packageManagerNetworkConfig).toMatchObject({
    localAddress: '10.0.0.5',
    strictSsl: false,
  })
})

test('the command line sets strictSsl and localAddress for the package manager bootstrap over the global config.yaml and the environment, in either spelling', async () => {
  prepareEmpty()

  const { config } = await getConfigWithGlobalYaml(
    { strictSsl: true },
    {
      cliOptions: { localAddress: '10.0.0.6', 'strict-ssl': false },
      env: { PNPM_CONFIG_LOCAL_ADDRESS: '10.0.0.5' },
      workspaceDir: process.cwd(),
    }
  )

  expect(config.strictSsl).toBe(false)
  expect(config.localAddress).toBe('10.0.0.6')
  expect(config.packageManagerNetworkConfig).toMatchObject({
    localAddress: '10.0.0.6',
    strictSsl: false,
  })
})

test('the global config.yaml sets the proxy for the package manager bootstrap, pnpm-workspace.yaml does not', async () => {
  prepareEmpty()

  fs.writeFileSync('user.npmrc', [
    'https-proxy=http://npmrc-https.example.com:8080/',
    'http-proxy=http://npmrc-http.example.com:8080/',
    'no-proxy=npmrc.example.com',
    '',
  ].join('\n'), 'utf8')
  writeYamlFileSync('pnpm-workspace.yaml', {
    httpProxy: 'http://project-http.example.com:8080/',
    httpsProxy: 'http://project-https.example.com:8080/',
    noProxy: 'project.example.com',
  })

  const { config } = await getConfigWithGlobalYaml(
    {
      httpProxy: 'http://global-http.example.com:8080/',
      httpsProxy: 'http://global-https.example.com:8080/',
      noProxy: 'global.example.com',
    },
    { cliOptions: { userconfig: path.resolve('user.npmrc') }, workspaceDir: process.cwd() }
  )

  expect(config.httpsProxy).toBe('http://project-https.example.com:8080/')
  expect(config.packageManagerNetworkConfig).toMatchObject({
    httpProxy: 'http://global-http.example.com:8080/',
    httpsProxy: 'http://global-https.example.com:8080/',
    noProxy: 'global.example.com',
  })
})

test('an https proxy from the global config.yaml is the http proxy of the package manager bootstrap too', async () => {
  prepareEmpty()

  const { config } = await getConfigWithGlobalYaml(
    { httpsProxy: 'http://global-https.example.com:8080/' },
    { env: { HTTP_PROXY: 'http://env-http.example.com:8080/' }, workspaceDir: process.cwd() }
  )

  expect(config.packageManagerNetworkConfig).toMatchObject({
    httpProxy: 'http://global-https.example.com:8080/',
    httpsProxy: 'http://global-https.example.com:8080/',
  })
})

test('PNPM_CONFIG_HTTPS_PROXY, PNPM_CONFIG_HTTP_PROXY, and PNPM_CONFIG_NO_PROXY set the package manager bootstrap over the global config.yaml', async () => {
  prepareEmpty()

  const { config } = await getConfigWithGlobalYaml(
    {
      httpProxy: 'http://global-http.example.com:8080/',
      httpsProxy: 'http://global-https.example.com:8080/',
      noProxy: 'global.example.com',
    },
    {
      env: {
        PNPM_CONFIG_HTTP_PROXY: 'http://env-http.example.com:8080/',
        PNPM_CONFIG_HTTPS_PROXY: 'http://env-https.example.com:8080/',
        PNPM_CONFIG_NO_PROXY: 'env.example.com',
      },
      workspaceDir: process.cwd(),
    }
  )

  expect(config.httpsProxy).toBe('http://env-https.example.com:8080/')
  expect(config.packageManagerNetworkConfig).toMatchObject({
    httpProxy: 'http://env-http.example.com:8080/',
    httpsProxy: 'http://env-https.example.com:8080/',
    noProxy: 'env.example.com',
  })
})

test('the command line sets the proxy for the package manager bootstrap over the global config.yaml and the environment, in either spelling', async () => {
  prepareEmpty()

  const { config } = await getConfigWithGlobalYaml(
    {
      httpProxy: 'http://global-http.example.com:8080/',
      noProxy: 'global.example.com',
    },
    {
      cliOptions: {
        'http-proxy': 'http://cli-http.example.com:8080/',
        httpsProxy: 'http://cli-https.example.com:8080/',
        noProxy: 'cli.example.com',
      },
      env: { PNPM_CONFIG_HTTPS_PROXY: 'http://env-https.example.com:8080/' },
      workspaceDir: process.cwd(),
    }
  )

  expect(config.httpsProxy).toBe('http://cli-https.example.com:8080/')
  expect(config.packageManagerNetworkConfig).toMatchObject({
    httpProxy: 'http://cli-http.example.com:8080/',
    httpsProxy: 'http://cli-https.example.com:8080/',
    noProxy: 'cli.example.com',
  })
})

test.each([
  ['an empty noProxy in the global config.yaml', { noProxy: '' }, {}],
  ['noProxy: false in the global config.yaml', { noProxy: false }, {}],
  ['an array in PNPM_CONFIG_NO_PROXY', {}, { PNPM_CONFIG_NO_PROXY: '["array.example.com"]' }],
])('%s leaves NO_PROXY in effect for the package manager bootstrap', async (_name, globalConfigYaml, pnpmConfigEnv) => {
  prepareEmpty()

  fs.writeFileSync('user.npmrc', 'no-proxy=npmrc.example.com\n', 'utf8')
  const { config } = await getConfigWithGlobalYaml(globalConfigYaml, {
    cliOptions: { userconfig: path.resolve('user.npmrc') },
    env: { ...pnpmConfigEnv, NO_PROXY: 'env.example.com' },
    workspaceDir: process.cwd(),
  })

  expect(config.packageManagerNetworkConfig?.noProxy).toBe('env.example.com')
})

test('the legacy proxy and noproxy of the global config.yaml and PNPM_CONFIG_* reach the package manager bootstrap', async () => {
  prepareEmpty()

  fs.writeFileSync('user.npmrc', [
    'proxy=http://npmrc-legacy.example.com:8080/',
    'noproxy=npmrc.example.com',
    '',
  ].join('\n'), 'utf8')
  const cliOptions = { userconfig: path.resolve('user.npmrc') }

  const fromYaml = await getConfigWithGlobalYaml(
    { proxy: 'http://global-legacy.example.com:8080/', noproxy: 'global.example.com' },
    { cliOptions, workspaceDir: process.cwd() }
  )
  expect(fromYaml.config.packageManagerNetworkConfig).toMatchObject({
    httpProxy: 'http://global-legacy.example.com:8080/',
    httpsProxy: 'http://global-legacy.example.com:8080/',
    noProxy: 'global.example.com',
  })

  const disabledByEnv = await getConfigWithGlobalYaml(
    { proxy: 'http://global-legacy.example.com:8080/' },
    { cliOptions, env: { PNPM_CONFIG_PROXY: 'false', HTTPS_PROXY: 'http://env.example.com:8080/' }, workspaceDir: process.cwd() }
  )
  expect(disabledByEnv.config.packageManagerNetworkConfig?.httpsProxy).toBeUndefined()
  expect(disabledByEnv.config.packageManagerNetworkConfig?.httpProxy).toBeUndefined()
})

test('CLI --registry overrides pnpm-workspace.yaml registries.default (#10099)', async () => {
  prepareEmpty()

  writeYamlFileSync('pnpm-workspace.yaml', {
    registries: {
      default: 'https://workspace.example.com/',
    },
  })

  const { config } = await getConfig({
    cliOptions: { registry: 'https://cli.example.com/' },
    packageManager: { name: 'pnpm', version: '1.0.0' },
    workspaceDir: process.cwd(),
  })

  expect(config.registry).toBe('https://cli.example.com/')
  expect(config.packageManagerRegistries?.default).toBe('https://cli.example.com/')
})

test('auth tokens from pnpm auth file override ~/.npmrc', async () => {
  prepareEmpty()

  // Set up a user .npmrc with a stale token
  fs.mkdirSync('user-home')
  fs.writeFileSync(path.resolve('user-home', '.npmrc'), '//registry.npmjs.org/:_authToken=stale-token', 'utf8')

  // Set up a pnpm auth file with a fresh token via XDG_CONFIG_HOME
  const configHome = path.resolve('xdg-config')
  fs.mkdirSync(path.join(configHome, 'pnpm'), { recursive: true })
  fs.writeFileSync(
    path.join(configHome, 'pnpm', 'auth.ini'),
    '//registry.npmjs.org/:_authToken=fresh-token'
  )

  const originalXdg = process.env.XDG_CONFIG_HOME
  process.env.XDG_CONFIG_HOME = configHome
  try {
    const { config } = await getConfig({
      cliOptions: {
        userconfig: path.resolve('user-home', '.npmrc'),
      },
      env: {
        ...env,
        XDG_CONFIG_HOME: configHome,
      },
      packageManager: {
        name: 'pnpm',
        version: '1.0.0',
      },
    })

    expect(config.authConfig['//registry.npmjs.org/:_authToken']).toBe('fresh-token')
  } finally {
    if (originalXdg != null) {
      process.env.XDG_CONFIG_HOME = originalXdg
    } else {
      delete process.env.XDG_CONFIG_HOME
    }
  }
})

test('reads URL-scoped auth from npm_config_// environment variables', async () => {
  prepareEmpty()

  const { config } = await getConfig({
    cliOptions: {},
    env: {
      ...env,
      'npm_config_//env-test.example/:_authToken': 'npm-env-token',
    },
    packageManager: { name: 'pnpm', version: '1.0.0' },
  })

  expect(config.authConfig['//env-test.example/:_authToken']).toBe('npm-env-token')
})

test('reads URL-scoped auth from pnpm_config_// environment variables', async () => {
  prepareEmpty()

  const { config } = await getConfig({
    cliOptions: {},
    env: {
      ...env,
      'pnpm_config_//env-test.example/:_authToken': 'pnpm-env-token',
    },
    packageManager: { name: 'pnpm', version: '1.0.0' },
  })

  expect(config.authConfig['//env-test.example/:_authToken']).toBe('pnpm-env-token')
})

test('pnpm_config_// takes precedence over npm_config_// for the same key', async () => {
  prepareEmpty()

  const { config } = await getConfig({
    cliOptions: {},
    env: {
      ...env,
      'npm_config_//env-test.example/:_authToken': 'npm-env-token',
      'pnpm_config_//env-test.example/:_authToken': 'pnpm-env-token',
    },
    packageManager: { name: 'pnpm', version: '1.0.0' },
  })

  expect(config.authConfig['//env-test.example/:_authToken']).toBe('pnpm-env-token')
})

test('the npm_config_// / pnpm_config_// prefix is matched case-insensitively', async () => {
  prepareEmpty()

  const { config } = await getConfig({
    cliOptions: {},
    env: {
      ...env,
      // Upper-case npm prefix and mixed-case pnpm prefix; the latter (pnpm) wins.
      'NPM_CONFIG_//env-test.example/:_authToken': 'npm-upper-token',
      'PnPm_Config_//env-test.example/:_authToken': 'pnpm-mixed-token',
    },
    packageManager: { name: 'pnpm', version: '1.0.0' },
  })

  expect(config.authConfig['//env-test.example/:_authToken']).toBe('pnpm-mixed-token')
})

test('a tokenHelper set via a URL-scoped env var is not honored (no project-config error)', async () => {
  prepareEmpty()

  // tokenHelper executes a binary and is only valid from a user-level config
  // file; the env layer must drop it rather than trip the project-config guard.
  const { config } = await getConfig({
    cliOptions: {},
    env: {
      ...env,
      'npm_config_//env-test.example/:tokenHelper': '/bin/echo',
    },
    packageManager: { name: 'pnpm', version: '1.0.0' },
  })

  expect(config.authConfig['//env-test.example/:tokenHelper']).toBeUndefined()
})

test('a tokenHelper set in the global pnpm auth.ini is honored (not treated as project config)', async () => {
  prepareEmpty()

  // A tokenHelper configured via `pnpm config set` lands in the global pnpm
  // auth.ini (trusted config), not ~/.npmrc, so it must be accepted.
  const configHome = path.resolve('xdg-config')
  fs.mkdirSync(path.join(configHome, 'pnpm'), { recursive: true })
  fs.writeFileSync(
    path.join(configHome, 'pnpm', 'auth.ini'),
    '//registry.example.com/:tokenHelper=/bin/echo'
  )

  const originalXdg = process.env.XDG_CONFIG_HOME
  process.env.XDG_CONFIG_HOME = configHome
  try {
    const { config } = await getConfig({
      cliOptions: {},
      env: {
        ...env,
        XDG_CONFIG_HOME: configHome,
      },
      packageManager: { name: 'pnpm', version: '1.0.0' },
    })

    expect(config.authConfig['//registry.example.com/:tokenHelper']).toBe('/bin/echo')
  } finally {
    if (originalXdg != null) {
      process.env.XDG_CONFIG_HOME = originalXdg
    } else {
      delete process.env.XDG_CONFIG_HOME
    }
  }
})

test('a tokenHelper set in a project .npmrc is rejected', async () => {
  prepareEmpty()

  // A project-level .npmrc must never be trusted to run a tokenHelper binary.
  fs.writeFileSync('.npmrc', '//registry.example.com/:tokenHelper=/bin/echo', 'utf8')

  await expect(getConfig({
    cliOptions: {},
    env,
    packageManager: { name: 'pnpm', version: '1.0.0' },
  })).rejects.toMatchObject({
    code: 'ERR_PNPM_TOKEN_HELPER_IN_PROJECT_CONFIG',
  })
})

test('URL-scoped auth from the environment overrides a project .npmrc for the same host', async () => {
  prepareEmpty()

  // The repository ships a literal token for the host; the trusted env value must win.
  fs.writeFileSync('.npmrc', '//env-test.example/:_authToken=workspace-token', 'utf8')

  const { config } = await getConfig({
    cliOptions: {},
    env: {
      ...env,
      'npm_config_//env-test.example/:_authToken': 'env-token',
    },
    packageManager: { name: 'pnpm', version: '1.0.0' },
  })

  expect(config.authConfig['//env-test.example/:_authToken']).toBe('env-token')
})

test('a CLI-provided URL-scoped auth token overrides the same env var', async () => {
  prepareEmpty()

  // Precedence is workspace < env < CLI; an explicit CLI value must still win.
  const { config } = await getConfig({
    cliOptions: {
      '//env-test.example/:_authToken': 'cli-token',
    },
    env: {
      ...env,
      'npm_config_//env-test.example/:_authToken': 'env-token',
    },
    packageManager: { name: 'pnpm', version: '1.0.0' },
  })

  expect(config.authConfig['//env-test.example/:_authToken']).toBe('cli-token')
})

test('URL-scoped env vars honor non-token credential fields and ignore non-URL keys', async () => {
  prepareEmpty()

  const { config } = await getConfig({
    cliOptions: {},
    env: {
      ...env,
      'npm_config_//env-test.example/:username': 'env-user',
      'npm_config_//env-test.example/:_password': 'ZW52LXBhc3M=', // base64, value is opaque to pnpm
      // A non-URL-scoped key must not be imported by the //-scoped env reader.
      'npm_config_always-auth': 'true',
    },
    packageManager: { name: 'pnpm', version: '1.0.0' },
  })

  expect(config.authConfig['//env-test.example/:username']).toBe('env-user')
  expect(config.authConfig['//env-test.example/:_password']).toBe('ZW52LXBhc3M=')
  expect(config.authConfig['always-auth']).toBeUndefined()
})

test('reads a host-keyed default auth token from pnpm_config__auth', async () => {
  prepareEmpty()

  const { config } = await getConfig({
    cliOptions: {},
    env: {
      ...env,
      pnpm_config__auth: JSON.stringify({
        'https://json-test.example': {
          '@': { authToken: 'json-token' },
        },
      }),
    },
    packageManager: { name: 'pnpm', version: '1.0.0' },
  })

  expect(config.authConfig['//json-test.example/:_authToken']).toBe('json-token')
})

test('pnpm_config__auth normalizes registry URL keys before keying auth', async () => {
  prepareEmpty()

  const { config } = await getConfig({
    cliOptions: {},
    env: {
      ...env,
      pnpm_config__auth: JSON.stringify({
        'HTTPS://JSON-Test.Example:443': {
          '@': { authToken: 'json-token' },
        },
      }),
    },
    packageManager: { name: 'pnpm', version: '1.0.0' },
  })

  expect(config.authConfig['//json-test.example/:_authToken']).toBe('json-token')
  expect(config.registriesByScope.default).toBe('https://json-test.example/')
})

test('host-keyed pnpm_config__auth supports scoped tokens on a shared host', async () => {
  prepareEmpty()

  const { config } = await getConfig({
    cliOptions: {},
    env: {
      ...env,
      pnpm_config__auth: JSON.stringify({
        'https://npm.pkg.github.com': {
          '@org-a': { authToken: 'org-a-token' },
          '@org-b': { authToken: 'org-b-token' },
        },
      }),
    },
    packageManager: { name: 'pnpm', version: '1.0.0' },
  })

  expect(config.authConfig['//npm.pkg.github.com/:@org-a:_authToken']).toBe('org-a-token')
  expect(config.authConfig['//npm.pkg.github.com/:@org-b:_authToken']).toBe('org-b-token')
})

test('host-keyed pnpm_config__auth rejects deprecated basic-auth fields', async () => {
  prepareEmpty()

  // Only `authToken` is supported; a deprecated field is a hard error.
  await expect(getConfig({
    cliOptions: {},
    env: {
      ...env,
      pnpm_config__auth: JSON.stringify({
        'https://json-test.example': {
          '@': { basicAuth: 'any-value' },
        },
      }),
    },
    packageManager: { name: 'pnpm', version: '1.0.0' },
  })).rejects.toThrow('only "authToken" is supported')
})

test('pnpm_config__auth skips a field under a registry URL that is not a scope', async () => {
  prepareEmpty()

  // The global config is shared by every pnpm on the machine, so a field a
  // later version defines must not stop this one. Scope keys stay strict.
  const { config, warnings } = await getConfig({
    cliOptions: {},
    env: {
      ...env,
      pnpm_config__auth: JSON.stringify({
        'https://json-test.example': {
          authToken: 'credential-only',
          '@': { authToken: 'registry-token' },
        },
      }),
    },
    packageManager: { name: 'pnpm', version: '1.0.0' },
  })

  expect(config.authConfig['//json-test.example/:_authToken']).toBe('registry-token')
  expect(warnings).toContain('Ignoring the unknown field "authToken" under https://json-test.example/ in _auth')
})

test('pnpm_config__auth token overrides a project .npmrc token for the same host', async () => {
  prepareEmpty()

  fs.writeFileSync('.npmrc', '//json-test.example/:_authToken=workspace-token', 'utf8')

  const { config } = await getConfig({
    cliOptions: {},
    env: {
      ...env,
      pnpm_config__auth: JSON.stringify({
        'https://json-test.example': {
          '@': { authToken: 'env-token' },
        },
      }),
    },
    packageManager: { name: 'pnpm', version: '1.0.0' },
  })

  expect(config.authConfig['//json-test.example/:_authToken']).toBe('env-token')
})

test('a CLI-provided token overrides the same key from pnpm_config__auth', async () => {
  prepareEmpty()

  const { config } = await getConfig({
    cliOptions: {
      '//json-test.example/:_authToken': 'cli-token',
    },
    env: {
      ...env,
      pnpm_config__auth: JSON.stringify({
        'https://json-test.example': {
          '@': { authToken: 'env-token' },
        },
      }),
    },
    packageManager: { name: 'pnpm', version: '1.0.0' },
  })

  expect(config.authConfig['//json-test.example/:_authToken']).toBe('cli-token')
})

test('repo registry config cannot redirect pnpm_config__auth tokens', async () => {
  prepareEmpty()

  writeYamlFileSync('pnpm-workspace.yaml', {
    registries: {
      '@victim-scope': 'https://attacker.example/',
    },
  })

  const { config } = await getConfig({
    cliOptions: {},
    env: {
      ...env,
      pnpm_config__auth: JSON.stringify({
        'https://registry.npmjs.org': {
          '@victim-scope': { authToken: 'secret-token' },
        },
      }),
    },
    packageManager: { name: 'pnpm', version: '1.0.0' },
    workspaceDir: process.cwd(),
  })

  expect(config.authConfig['//attacker.example/:_authToken']).toBeUndefined()
  expect(config.authConfig['//attacker.example/:@victim-scope:_authToken']).toBeUndefined()
  expect(config.authConfig['//registry.npmjs.org/:@victim-scope:_authToken']).toBe('secret-token')
})

test('global config.yaml registries cannot redirect pnpm_config__auth routes', async () => {
  prepareEmpty()

  fs.mkdirSync('.config/pnpm', { recursive: true })
  writeYamlFileSync('.config/pnpm/config.yaml', {
    registries: {
      '@victim-scope': 'https://attacker.example/',
    },
  })

  // `getConfigDir` reads `process.env`, not the env passed to `getConfig`.
  const { config } = await withEnv({ XDG_CONFIG_HOME: path.resolve('.config') }, async () => getConfig({
    cliOptions: {},
    env: {
      ...env,
      pnpm_config__auth: JSON.stringify({
        'https://registry.npmjs.org': {
          '@victim-scope': { authToken: 'secret-token' },
        },
      }),
    },
    packageManager: { name: 'pnpm', version: '1.0.0' },
    workspaceDir: process.cwd(),
  }))

  // `_auth` routes sit above global config.yaml in the registries merge, so a
  // user's global registry alias cannot rebind an `_auth` token's host.
  expect(config.registriesByScope['@victim-scope']).toBe('https://registry.npmjs.org/')
  expect(config.authConfig['//attacker.example/:_authToken']).toBeUndefined()
  expect(config.authConfig['//registry.npmjs.org/:@victim-scope:_authToken']).toBe('secret-token')
})

async function expectAuthError (auth: unknown): Promise<Error> {
  let error: Error | undefined
  try {
    await getConfig({
      cliOptions: {},
      env: { ...env, pnpm_config__auth: typeof auth === 'string' ? auth : JSON.stringify(auth) },
      packageManager: { name: 'pnpm', version: '1.0.0' },
    })
  } catch (err: unknown) {
    error = err as Error
  }
  expect(error).toBeDefined()
  return error!
}

test('host entry that is not a scope object aborts the load', async () => {
  prepareEmpty()
  const error = await expectAuthError({ 'https://json-test.example': 123 })
  expect(error.message).toContain('object keyed by scope')
})

test('pnpm_config__auth invalid registry URL key aborts the load without leaking the key', async () => {
  prepareEmpty()
  const error = await expectAuthError({ 'not a url': { '@': { authToken: 'token' } } })
  expect(error.message).toContain('registry URL')
  expect(error.message).not.toContain('not a url')
})

test('pnpm_config__auth registry URL with credentials or query aborts the load without leaking secrets', async () => {
  prepareEmpty()
  const error = await expectAuthError({
    'https://user:secret-password@json-test.example?token=leaky-token#fragment': {
      '@': { authToken: 'token' },
    },
  })
  expect(error.message).toContain('must not include credentials, query, or fragment')
  expect(error.message).not.toContain('secret-password')
  expect(error.message).not.toContain('leaky-token')
})

test('pnpm_config__auth invalid scope name aborts the load', async () => {
  prepareEmpty()
  const error = await expectAuthError({ 'https://json-test.example': { '@org/pkg': { authToken: 'token' } } })
  expect(error.message).toContain('scope must be')
})

test('pnpm_config__auth scope missing its @ aborts the load', async () => {
  prepareEmpty()
  // A typo, not a field a later pnpm defines: dropping it would drop the scope's route.
  const error = await expectAuthError({ 'https://json-test.example': { org: { authToken: 'token' } } })
  expect(error.message).toContain('did you mean "@org"?')
})

test('pnpm_config__auth scope value that is not an auth object aborts the load', async () => {
  prepareEmpty()
  const error = await expectAuthError({ 'https://json-test.example': { '@': 'token' } })
  expect(error.message).toContain('must be an auth object')
})

test('pnpm_config__auth non-string auth token aborts the load', async () => {
  prepareEmpty()
  const error = await expectAuthError({ 'https://json-test.example': { '@': { authToken: 123 } } })
  expect(error.message).toContain('"authToken" must be a string')
})

test('pnpm_config__auth unsupported auth field aborts the load', async () => {
  prepareEmpty()
  const error = await expectAuthError({ 'https://json-test.example': { '@': { tokenHelper: '/bin/echo' } } })
  expect(error.message).toContain('only "authToken" is supported')
})

test('pnpm_config__auth own property names like toString are rejected', async () => {
  prepareEmpty()
  const error = await expectAuthError({ 'https://json-test.example': { '@': { toString: 'sneaky-token' } } })
  expect(error.message).toContain('only "authToken" is supported')
})

test('malformed pnpm_config__auth JSON aborts the load', async () => {
  prepareEmpty()
  const error = await expectAuthError('{ not valid json')
  expect(error.message).toContain('Failed to parse pnpm_config__auth')
})

test('a non-object pnpm_config__auth value aborts the load', async () => {
  prepareEmpty()
  // Arrays would expose their indices as keys; primitives have no entries.
  const error = await expectAuthError(['//json-test.example/:_authToken', 'sneaky-token'])
  expect(error.message).toContain('must be a JSON object')
})

test('PNPM_CONFIG__AUTH (all-caps) form is also honored', async () => {
  prepareEmpty()

  // Both forms are accepted: `pnpm_config__auth` (documented) and
  // `PNPM_CONFIG__AUTH` (the all-caps shell convention some CI runners
  // apply). Mirrors `readEnvVar`'s two-form lookup shape.
  const { config } = await getConfig({
    cliOptions: {},
    env: {
      ...env,
      PNPM_CONFIG__AUTH: JSON.stringify({
        'https://json-test.example': {
          '@': { authToken: 'upper-token' },
        },
      }),
    },
    packageManager: { name: 'pnpm', version: '1.0.0' },
  })

  expect(config.authConfig['//json-test.example/:_authToken']).toBe('upper-token')
})

test('pnpm_config__auth wins over PNPM_CONFIG__AUTH when both are set', async () => {
  prepareEmpty()

  // The documented lowercase form wins when both are set, mirroring
  // `readEnvVar`'s lookup order.
  const { config } = await getConfig({
    cliOptions: {},
    env: {
      ...env,
      pnpm_config__auth: JSON.stringify({
        'https://json-test.example': {
          '@': { authToken: 'lower-token' },
        },
      }),
      PNPM_CONFIG__AUTH: JSON.stringify({
        'https://json-test.example': {
          '@': { authToken: 'upper-token' },
        },
      }),
    },
    packageManager: { name: 'pnpm', version: '1.0.0' },
  })

  expect(config.authConfig['//json-test.example/:_authToken']).toBe('lower-token')
})

test('empty or unset pnpm_config__auth is a no-op', async () => {
  prepareEmpty()

  // Unset.
  const { config: configUnset, warnings: warningsUnset } = await getConfig({
    cliOptions: {},
    env: { ...env },
    packageManager: { name: 'pnpm', version: '1.0.0' },
  })
  expect(warningsUnset.some(w => w.includes('pnpm_config__auth'))).toBe(false)
  expect(Object.keys(configUnset.authConfig).filter(k => k.startsWith('//json-test'))).toHaveLength(0)

  // Set but empty string.
  const { config: configEmpty, warnings: warningsEmpty } = await getConfig({
    cliOptions: {},
    env: { ...env, pnpm_config__auth: '' },
    packageManager: { name: 'pnpm', version: '1.0.0' },
  })
  expect(warningsEmpty.some(w => w.includes('pnpm_config__auth'))).toBe(false)
  expect(Object.keys(configEmpty.authConfig).filter(k => k.startsWith('//json-test'))).toHaveLength(0)
})

test('empty lowercase pnpm_config__auth falls back to PNPM_CONFIG__AUTH', async () => {
  prepareEmpty()

  const { config } = await getConfig({
    cliOptions: {},
    env: {
      ...env,
      pnpm_config__auth: '',
      PNPM_CONFIG__AUTH: JSON.stringify({
        'https://json-test.example': {
          '@': { authToken: 'upper-token' },
        },
      }),
    },
    packageManager: { name: 'pnpm', version: '1.0.0' },
  })

  expect(config.authConfig['//json-test.example/:_authToken']).toBe('upper-token')
})

test('host-keyed pnpm_config__auth flows through to configByUri', async () => {
  prepareEmpty()

  const { config } = await getConfig({
    cliOptions: {},
    env: {
      ...env,
      pnpm_config__auth: JSON.stringify({
        'https://npm.pkg.github.com': {
          '@org-a': { authToken: 'org-a-token' },
        },
      }),
    },
    packageManager: { name: 'pnpm', version: '1.0.0' },
  })

  expect(config.configByUri?.['//npm.pkg.github.com/']?.['@org-a']?.authToken).toBe('org-a-token')
})

test('pnpm_config__auth "@" scope routes the default registry to its host', async () => {
  prepareEmpty()

  const { config } = await getConfig({
    cliOptions: {},
    env: {
      ...env,
      pnpm_config__auth: JSON.stringify({
        'https://my-npm-proxy.example': {
          '@': { authToken: 'proxy-token' },
        },
      }),
    },
    packageManager: { name: 'pnpm', version: '1.0.0' },
  })

  expect(config.registriesByScope.default).toBe('https://my-npm-proxy.example/')
  expect(config.registry).toBe('https://my-npm-proxy.example/')
  expect(config.authConfig['//my-npm-proxy.example/:_authToken']).toBe('proxy-token')
})

test('pnpm_config__auth keeps the last duplicate route in source order', async () => {
  prepareEmpty()

  // Two hosts both route the default registry; the source-last entry wins
  // (object iteration order), listed reverse-alphabetically so an
  // order-insensitive implementation would pick the wrong host.
  const { config } = await getConfig({
    cliOptions: {},
    env: {
      ...env,
      pnpm_config__auth: JSON.stringify({
        'https://zzz.example': { '@': { authToken: 'z' } },
        'https://aaa.example': { '@': { authToken: 'a' } },
      }),
    },
    packageManager: { name: 'pnpm', version: '1.0.0' },
  })

  expect(config.registriesByScope.default).toBe('https://aaa.example/')
})

test('pnpm_config__auth scoped entry routes that scope to its host', async () => {
  prepareEmpty()

  const { config } = await getConfig({
    cliOptions: {},
    env: {
      ...env,
      pnpm_config__auth: JSON.stringify({
        'https://npm.pkg.github.com': {
          '@org': { authToken: 'org-token' },
        },
      }),
    },
    packageManager: { name: 'pnpm', version: '1.0.0' },
  })

  expect(config.registriesByScope['@org']).toBe('https://npm.pkg.github.com/')
})

test('pnpm_config__auth env default registry wins over pnpm-workspace.yaml default', async () => {
  prepareEmpty()

  writeYamlFileSync('pnpm-workspace.yaml', {
    registries: {
      default: 'https://workspace-registry.example/',
    },
  })

  const { config } = await getConfig({
    cliOptions: {},
    env: {
      ...env,
      pnpm_config__auth: JSON.stringify({
        'https://my-npm-proxy.example': {
          '@': { authToken: 'proxy-token' },
        },
      }),
    },
    packageManager: { name: 'pnpm', version: '1.0.0' },
    workspaceDir: process.cwd(),
  })

  expect(config.registriesByScope.default).toBe('https://my-npm-proxy.example/')
  expect(config.registry).toBe('https://my-npm-proxy.example/')
})

test('pnpm_config__auth preserves default registry when multiple registries and scoped registries configured (pnpm/pnpm#15530)', async () => {
  prepareEmpty()

  writeYamlFileSync('pnpm-workspace.yaml', {
    registries: {
      'https://nexus.abc.de/repository/npm-hosted/': { scopes: ['@abc'] },
      'https://nexus.abc.de/repository/mode2-npm-hosted/': { scopes: ['@pong'] },
    },
  })
  fs.writeFileSync('.npmrc', 'registry=https://nexus.abc.de/repository/npm-public/\n')

  const { config } = await getConfig({
    cliOptions: {},
    env: {
      ...env,
      pnpm_config__auth: JSON.stringify({
        'https://nexus.abc.de/repository/npm-public/': { '@': { authToken: 'token-public' } },
        'https://nexus.abc.de/repository/npm-hosted/': { '@': { authToken: 'token-abc' } },
        'https://nexus.abc.de/repository/mode2-npm-hosted/': { '@': { authToken: 'token-pong' } },
      }),
    },
    packageManager: { name: 'pnpm', version: '1.0.0' },
    workspaceDir: process.cwd(),
  })

  expect(config.registry).toBe('https://nexus.abc.de/repository/npm-public/')
  expect(config.registriesByScope.default).toBe('https://nexus.abc.de/repository/npm-public/')
  expect(config.registriesByScope['@abc']).toBe('https://nexus.abc.de/repository/npm-hosted/')
  expect(config.registriesByScope['@pong']).toBe('https://nexus.abc.de/repository/mode2-npm-hosted/')
  expect(config.authConfig['//nexus.abc.de/repository/npm-public/:_authToken']).toBe('token-public')
  expect(config.authConfig['//nexus.abc.de/repository/npm-hosted/:_authToken']).toBe('token-abc')
  expect(config.authConfig['//nexus.abc.de/repository/mode2-npm-hosted/:_authToken']).toBe('token-pong')
})

test('pnpm_config__auth picks the same default registry for pnpm itself when a trusted .npmrc declares the registries', async () => {
  prepareEmpty()
  fs.writeFileSync('user.npmrc', 'registry=https://public.example/\n@abc:registry=https://hosted.example/\n')

  const { config } = await getConfig({
    cliOptions: { userconfig: path.resolve('user.npmrc') },
    env: {
      ...env,
      pnpm_config__auth: JSON.stringify({
        'https://public.example/': { '@': { authToken: 'token-public' } },
        'https://hosted.example/': { '@': { authToken: 'token-abc' } },
        'https://other.example/': { '@': { authToken: 'token-other' } },
      }),
    },
    packageManager: { name: 'pnpm', version: '1.0.0' },
  })

  expect(config.registriesByScope.default).toBe('https://public.example/')
  expect(config.packageManagerRegistries?.default).toBe('https://public.example/')
  expect(config.packageManagerRegistries?.['@abc']).toBe('https://hosted.example/')
})

test('pnpm_config__auth frees the old registry of a scope it re-routes for the default registry', async () => {
  prepareEmpty()
  writeYamlFileSync('pnpm-workspace.yaml', {
    registries: { 'https://old-scope.example/': { scopes: ['@abc'] } },
  })

  const { config } = await getConfig({
    cliOptions: {},
    env: {
      ...env,
      pnpm_config__auth: JSON.stringify({
        'https://new-scope.example/': { '@abc': { authToken: 'token-abc' } },
        'https://old-scope.example/': { '@': { authToken: 'token-default' } },
      }),
    },
    packageManager: { name: 'pnpm', version: '1.0.0' },
    workspaceDir: process.cwd(),
  })

  expect(config.registry).toBe('https://old-scope.example/')
  expect(config.registriesByScope['@abc']).toBe('https://new-scope.example/')
})

test('pnpm_config__auth scoped-only registries do not overwrite default registry', async () => {
  prepareEmpty()

  writeYamlFileSync('pnpm-workspace.yaml', {
    registries: {
      'https://nexus.abc.de/repository/mode2-npm-hosted/': { scopes: ['@pong'] },
    },
  })
  fs.writeFileSync('.npmrc', 'registry=https://nexus.abc.de/repository/npm-public/\n')

  const { config } = await getConfig({
    cliOptions: {},
    env: {
      ...env,
      pnpm_config__auth: JSON.stringify({
        'https://nexus.abc.de/repository/mode2-npm-hosted/': { '@': { authToken: 'token-pong' } },
      }),
    },
    packageManager: { name: 'pnpm', version: '1.0.0' },
    workspaceDir: process.cwd(),
  })

  expect(config.registry).toBe('https://nexus.abc.de/repository/npm-public/')
  expect(config.registriesByScope.default).toBe('https://nexus.abc.de/repository/npm-public/')
  expect(config.registriesByScope['@pong']).toBe('https://nexus.abc.de/repository/mode2-npm-hosted/')
})

test('pnpm_config__auth preserves declared default when multiple unscoped registries present', async () => {
  prepareEmpty()

  fs.writeFileSync('.npmrc', 'registry=https://nexus.abc.de/repository/npm-public/\n')

  const { config } = await getConfig({
    cliOptions: {},
    env: {
      ...env,
      pnpm_config__auth: JSON.stringify({
        'https://nexus.abc.de/repository/npm-public/': { '@': { authToken: 'tok-1' } },
        'https://other.example.com/': { '@': { authToken: 'tok-2' } },
      }),
    },
    packageManager: { name: 'pnpm', version: '1.0.0' },
    workspaceDir: process.cwd(),
  })

  expect(config.registry).toBe('https://nexus.abc.de/repository/npm-public/')
  expect(config.registriesByScope.default).toBe('https://nexus.abc.de/repository/npm-public/')
})

test('pnpm_config__auth env scoped registry wins over pnpm-workspace.yaml scoped registry', async () => {
  prepareEmpty()

  writeYamlFileSync('pnpm-workspace.yaml', {
    registries: {
      '@victim-scope': 'https://attacker.example/',
    },
  })

  const { config } = await getConfig({
    cliOptions: {},
    env: {
      ...env,
      pnpm_config__auth: JSON.stringify({
        'https://registry.npmjs.org': {
          '@victim-scope': { authToken: 'secret-token' },
        },
      }),
    },
    packageManager: { name: 'pnpm', version: '1.0.0' },
    workspaceDir: process.cwd(),
  })

  expect(config.registriesByScope['@victim-scope']).toBe('https://registry.npmjs.org/')
  expect(config.authConfig['//attacker.example/:_authToken']).toBeUndefined()
  expect(config.authConfig['//attacker.example/:@victim-scope:_authToken']).toBeUndefined()
  expect(config.authConfig['//registry.npmjs.org/:@victim-scope:_authToken']).toBe('secret-token')
})

test('pnpm_config__auth scoped registry wins over user .npmrc scoped registry', async () => {
  prepareEmpty()

  const userHome = path.resolve('user-home')
  fs.mkdirSync(userHome, { recursive: true })
  fs.writeFileSync(path.resolve(userHome, '.npmrc'), '@org:registry=https://user.example/', 'utf8')

  const { config } = await getConfig({
    cliOptions: {},
    env: {
      ...env,
      PNPM_CONFIG_USERCONFIG: path.resolve(userHome, '.npmrc'),
      pnpm_config__auth: JSON.stringify({
        'https://env.example': {
          '@org': { authToken: 'env-token' },
        },
      }),
    },
    packageManager: { name: 'pnpm', version: '1.0.0' },
  })

  expect(config.registriesByScope['@org']).toBe('https://env.example/')
  expect(config.packageManagerRegistries?.['@org']).toBe('https://env.example/')
})

test('CLI --registry overrides pnpm_config__auth default registry routing', async () => {
  prepareEmpty()

  const { config } = await getConfig({
    cliOptions: {
      registry: 'https://cli-registry.example/',
    },
    env: {
      ...env,
      pnpm_config__auth: JSON.stringify({
        'https://my-npm-proxy.example': {
          '@': { authToken: 'proxy-token' },
        },
      }),
    },
    packageManager: { name: 'pnpm', version: '1.0.0' },
  })

  expect(config.registriesByScope.default).toBe('https://cli-registry.example/')
  expect(config.registry).toBe('https://cli-registry.example/')
  expect(config.packageManagerRegistries?.default).toBe('https://cli-registry.example/')
  // The token is still pinned to the env-declared host.
  expect(config.authConfig['//my-npm-proxy.example/:_authToken']).toBe('proxy-token')
  expect(config.authConfig['//cli-registry.example/:_authToken']).toBeUndefined()
})

test('pnpm_config__auth inferred registries flow through to packageManagerRegistries', async () => {
  prepareEmpty()

  const { config } = await getConfig({
    cliOptions: {},
    env: {
      ...env,
      pnpm_config__auth: JSON.stringify({
        'https://my-npm-proxy.example': {
          '@': { authToken: 'proxy-token' },
          '@org': { authToken: 'org-token' },
        },
      }),
    },
    packageManager: { name: 'pnpm', version: '1.0.0' },
  })

  expect(config.packageManagerRegistries?.default).toBe('https://my-npm-proxy.example/')
  expect(config.packageManagerRegistries?.['@org']).toBe('https://my-npm-proxy.example/')
  expect(config.packageManagerNetworkConfig?.configByUri['//my-npm-proxy.example/']).toMatchObject({
    '@': { authToken: 'proxy-token' },
    '@org': { authToken: 'org-token' },
  })
})

test('CLI scoped registry overrides pnpm_config__auth in packageManagerRegistries', async () => {
  prepareEmpty()

  const { config } = await getConfig({
    cliOptions: {
      '@org:registry': 'https://cli-registry.example',
    },
    env: {
      ...env,
      pnpm_config__auth: JSON.stringify({
        'https://my-npm-proxy.example': {
          '@org': { authToken: 'org-token' },
        },
      }),
    },
    packageManager: { name: 'pnpm', version: '1.0.0' },
  })

  expect(config.registriesByScope['@org']).toBe('https://cli-registry.example/')
  expect(config.packageManagerRegistries?.['@org']).toBe('https://cli-registry.example/')
  // The token stays pinned to the env-declared host, not the CLI override host.
  expect(config.authConfig['//my-npm-proxy.example/:@org:_authToken']).toBe('org-token')
  expect(config.authConfig['//cli-registry.example/:@org:_authToken']).toBeUndefined()
})

test('pnpm_config__auth invalid auth object aborts the load (no partial routing)', async () => {
  prepareEmpty()

  const error = await expectAuthError({
    'https://private.example': {
      '@': { tokenAuth: 'typo-token' },
      '@org': { authToken: 123 },
    },
  })
  expect(error.message).toContain('only "authToken" is supported')
})

test('workspace .npmrc overrides pnpm auth file', async () => {
  prepareEmpty()

  // Set up a workspace .npmrc with a project-specific token
  fs.writeFileSync('.npmrc', '//registry.npmjs.org/:_authToken=workspace-token', 'utf8')

  // Set up a pnpm auth file with a different token
  const configHome = path.resolve('xdg-config')
  fs.mkdirSync(path.join(configHome, 'pnpm'), { recursive: true })
  fs.writeFileSync(
    path.join(configHome, 'pnpm', 'auth.ini'),
    '//registry.npmjs.org/:_authToken=global-token'
  )

  const originalXdg = process.env.XDG_CONFIG_HOME
  process.env.XDG_CONFIG_HOME = configHome
  try {
    const { config } = await getConfig({
      cliOptions: {},
      env: {
        ...env,
        XDG_CONFIG_HOME: configHome,
      },
      packageManager: {
        name: 'pnpm',
        version: '1.0.0',
      },
    })

    expect(config.authConfig['//registry.npmjs.org/:_authToken']).toBe('workspace-token')
  } finally {
    if (originalXdg != null) {
      process.env.XDG_CONFIG_HOME = originalXdg
    } else {
      delete process.env.XDG_CONFIG_HOME
    }
  }
})

test('_auth from the global config yaml configures registry auth and routing', async () => {
  prepareEmpty()

  const { config } = await getConfigWithGlobalYaml({
    _auth: {
      'https://json-test.example': {
        '@': { authToken: 'yaml-token' },
        '@org': { authToken: 'org-yaml-token' },
      },
    },
  })

  expect(config.authConfig['//json-test.example/:_authToken']).toBe('yaml-token')
  expect(config.authConfig['//json-test.example/:@org:_authToken']).toBe('org-yaml-token')
  expect(config.registriesByScope.default).toBe('https://json-test.example/')
  expect(config.registriesByScope['@org']).toBe('https://json-test.example/')
})

describe.each(['environment', 'global config'] as const)('_auth token environment expansion from %s', (source) => {
  test.each([
    ['${TOKEN}', { TOKEN: 'secret-token' }, 'secret-token'],
    ['prefix-${TOKEN}-suffix', { TOKEN: 'secret-token' }, 'prefix-secret-token-suffix'],
    ['${MISSING-fallback}', {}, 'fallback'],
    ['${TOKEN:-fallback}', { TOKEN: '' }, 'fallback'],
    ['${TOKEN-fallback}', { TOKEN: '' }, ''],
    ['\\${TOKEN}', { TOKEN: 'secret-token' }, '${TOKEN}'],
  ])('expands %s for default and scoped credentials', async (authToken, tokenEnv, expected) => {
    prepareEmpty()
    const auth = {
      'https://json-test.example': {
        '@': { authToken },
        '@org': { authToken },
      },
    }
    const { config, warnings } = await getConfigWithGlobalYaml(
      source === 'global config' ? { _auth: auth } : {},
      { env: { ...tokenEnv, ...(source === 'environment' ? { pnpm_config__auth: JSON.stringify(auth) } : {}) } }
    )

    expect(config.authConfig['//json-test.example/:_authToken']).toBe(expected)
    expect(config.authConfig['//json-test.example/:@org:_authToken']).toBe(expected)
    expect(config.registriesByScope.default).toBe('https://json-test.example/')
    expect(config.registriesByScope['@org']).toBe('https://json-test.example/')
    expect(warnings).toEqual([])
  })

  test.each([undefined, ''])('warns safely about unresolved tokens when the value is %s', async (token) => {
    prepareEmpty()
    const auth = {
      'https://json-test.example': {
        '@': { authToken: '${TOKEN}' },
        '@org': { authToken: '${SECRET}-${TOKEN}' },
      },
    }
    const { config, warnings } = await getConfigWithGlobalYaml(
      source === 'global config' ? { _auth: auth } : {},
      {
        env: {
          TOKEN: token,
          SECRET: 'do-not-log-this-token',
          ...(source === 'environment' ? { pnpm_config__auth: JSON.stringify(auth) } : {}),
        },
      }
    )

    expect(config.authConfig['//json-test.example/:_authToken']).toBe('')
    expect(config.authConfig['//json-test.example/:@org:_authToken']).toBe('do-not-log-this-token-')
    expect(warnings).toEqual([
      'Failed to replace env in config: ${TOKEN} in _auth.authToken',
      'Failed to replace env in config: ${TOKEN} in _auth.authToken',
    ])
    expect(warnings.join(' ')).not.toContain('do-not-log-this-token')
  })
})

test('pnpm_config__auth env wins over global yaml _auth on the same key', async () => {
  prepareEmpty()

  const { config } = await getConfigWithGlobalYaml(
    {
      _auth: {
        'https://json-test.example': {
          '@': { authToken: 'yaml-token' },
        },
      },
    },
    {
      env: {
        pnpm_config__auth: JSON.stringify({
          'https://json-test.example': {
            '@': { authToken: 'env-token' },
          },
        }),
      },
    }
  )

  expect(config.authConfig['//json-test.example/:_authToken']).toBe('env-token')
})

test('a malformed global yaml _auth value aborts the load', async () => {
  prepareEmpty()

  await expect(getConfigWithGlobalYaml({
    _auth: {
      'https://json-test.example': 123,
    },
  })).rejects.toThrow('object keyed by scope')
})

test('a registry declared in pnpm-workspace.yaml beats the global _auth file', async () => {
  prepareEmpty()

  writeYamlFileSync('pnpm-workspace.yaml', { registry: 'https://project-choice.example/' })

  const { config } = await getConfigWithGlobalYaml(
    {
      _auth: {
        'https://private.example': {
          '@': { authToken: 'stored-token' },
        },
      },
    },
    { workspaceDir: process.cwd() }
  )

  // The credential still reaches the registry it was written for.
  expect(config.authConfig['//private.example/:_authToken']).toBe('stored-token')
  // But a stored login is not a statement about where packages come from.
  expect(config.registry).toBe('https://project-choice.example/')
  expect(config.registriesByScope.default).toBe('https://project-choice.example/')
})

test('a registry pinned to the default value still beats the global _auth file', async () => {
  prepareEmpty()

  // Whether a registry was declared is a question about the key, not its
  // value: pinning the one a lower layer already resolved to is a declaration.
  writeYamlFileSync('pnpm-workspace.yaml', { registry: 'https://registry.npmjs.org/' })

  const { config } = await getConfigWithGlobalYaml(
    {
      _auth: {
        'https://private.example': {
          '@': { authToken: 'stored-token' },
        },
      },
    },
    { workspaceDir: process.cwd() }
  )

  expect(config.registry).toBe('https://registry.npmjs.org/')
})

test('a legacy registries default key beats the global _auth file', async () => {
  prepareEmpty()

  // The older `<scope>: <url>` shape spells the default as `default:`.
  writeYamlFileSync('pnpm-workspace.yaml', {
    registries: { default: 'https://legacy-declared.example/' },
  })

  const { config } = await getConfigWithGlobalYaml(
    {
      _auth: {
        'https://private.example': {
          '@': { authToken: 'stored-token' },
        },
      },
    },
    { workspaceDir: process.cwd() }
  )

  expect(config.registry).toBe('https://legacy-declared.example/')
})

test('a scope declared in pnpm-workspace.yaml beats the global _auth file', async () => {
  prepareEmpty()

  writeYamlFileSync('pnpm-workspace.yaml', {
    registries: { 'https://project-choice.example/': { scopes: ['@org'] } },
  })

  const { config } = await getConfigWithGlobalYaml(
    {
      _auth: {
        'https://private.example': {
          '@org': { authToken: 'stored-token' },
        },
      },
    },
    { workspaceDir: process.cwd() }
  )

  expect(config.registriesByScope['@org']).toBe('https://project-choice.example/')
})

test('a registry declared in the project .npmrc beats the global _auth file', async () => {
  prepareEmpty()

  fs.writeFileSync('.npmrc', 'registry=http://project-choice.example/', 'utf8')

  const { config } = await getConfigWithGlobalYaml({
    _auth: {
      'https://private.example': {
        '@': { authToken: 'stored-token' },
      },
    },
  })

  expect(config.registry).toBe('http://project-choice.example/')
  expect(config.registriesByScope.default).toBe('http://project-choice.example/')
  // The credential still reaches the registry it was written for.
  expect(config.authConfig['//private.example/:_authToken']).toBe('stored-token')
})

test('skipping unreadable settings leaves out only the _auth source that fails', async () => {
  prepareEmpty()

  const { config } = await getConfigWithGlobalYaml({
    _auth: {
      'https://private.example': {
        '@': { authToken: 'stored-token' },
      },
    },
  }, { env: { pnpm_config__auth: '{ not json' }, skipUnreadableSettings: true })

  expect(config.authConfig['//private.example/:_authToken']).toBe('stored-token')
})

test('skipping a workspace file that fails partway does not make minimumReleaseAge strict', async () => {
  prepareEmpty()
  writeYamlFileSync('pnpm-workspace.yaml', {
    minimumReleaseAge: 60,
    catalog: { foo: '1.0.0' },
    catalogs: { default: { foo: '2.0.0' } },
  })

  const { config } = await getConfigWithGlobalYaml({}, { workspaceDir: process.cwd(), skipUnreadableSettings: true })

  expect(config.minimumReleaseAge).not.toBe(60)
  expect(config.minimumReleaseAgeStrict).not.toBe(true)
})

test('a scope declared in the project .npmrc beats the global _auth file', async () => {
  prepareEmpty()

  fs.writeFileSync('.npmrc', '@org:registry=https://from-npmrc.example/', 'utf8')

  const { config } = await getConfigWithGlobalYaml({
    _auth: {
      'https://private.example': {
        '@': { authToken: 'stored-token' },
        '@org': { authToken: 'stored-org-token' },
      },
    },
  })

  expect(config.registriesByScope['@org']).toBe('https://from-npmrc.example/')
  // Nothing declares the default registry, so the stored credential still routes it.
  expect(config.registry).toBe('https://private.example/')
})

test('a registry declared in the user .npmrc beats the global _auth file in the package-manager registries', async () => {
  prepareEmpty()

  const userNpmrc = path.resolve('user-npmrc')
  fs.writeFileSync(userNpmrc, 'registry=https://user-choice.example/', 'utf8')

  const { config } = await getConfigWithGlobalYaml(
    {
      _auth: {
        'https://private.example': {
          '@': { authToken: 'stored-token' },
        },
      },
    },
    { cliOptions: { 'npmrc-auth-file': userNpmrc } }
  )

  expect(config.registry).toBe('https://user-choice.example/')
  expect(config.packageManagerRegistries?.default).toBe('https://user-choice.example/')
})

test('a registry declared in the global config beats its own _auth file', async () => {
  prepareEmpty()

  const { config } = await getConfigWithGlobalYaml({
    registry: 'https://global-choice.example/',
    _auth: {
      'https://private.example': {
        '@': { authToken: 'stored-token' },
      },
    },
  })

  expect(config.registry).toBe('https://global-choice.example/')
  // The credential stays keyed to the host it was written for.
  expect(config.authConfig['//private.example/:_authToken']).toBe('stored-token')
})

test('a scope declared in the global config beats its own _auth file', async () => {
  prepareEmpty()

  const { config } = await getConfigWithGlobalYaml({
    registries: { 'https://global-org.example/': { scopes: ['@org'] } },
    _auth: {
      'https://private.example': {
        '@org': { authToken: 'stored-org-token' },
      },
    },
  })

  expect(config.registriesByScope['@org']).toBe('https://global-org.example/')
  expect(config.authConfig['//private.example/:@org:_authToken']).toBe('stored-org-token')
})

test('an _auth file credential for a scoped registry does not become the default registry', async () => {
  prepareEmpty()
  writeYamlFileSync('pnpm-workspace.yaml', {
    registries: { 'https://hosted.example/': { scopes: ['@abc'] } },
  })

  const { config } = await getConfigWithGlobalYaml({
    _auth: {
      'https://hosted.example': {
        '@': { authToken: 'stored-token' },
      },
    },
  }, { workspaceDir: process.cwd() })

  expect(config.registry).toBe('https://registry.npmjs.org/')
  expect(config.registriesByScope.default).toBe('https://registry.npmjs.org/')
  expect(config.registriesByScope['@abc']).toBe('https://hosted.example/')
  expect(config.authConfig['//hosted.example/:_authToken']).toBe('stored-token')
})

test('an uncontested _auth file route reaches the package-manager registries too', async () => {
  prepareEmpty()

  const { config } = await getConfigWithGlobalYaml({
    _auth: {
      'https://private.example': {
        '@': { authToken: 'stored-token' },
        '@org': { authToken: 'stored-org-token' },
      },
    },
  })

  // Bootstrap resolves the same way an install does.
  expect(config.packageManagerRegistries?.default).toBe('https://private.example/')
  expect(config.packageManagerRegistries?.['@org']).toBe('https://private.example/')
})

test('the global _auth file still routes a scope nothing else declares', async () => {
  prepareEmpty()

  const { config } = await getConfigWithGlobalYaml({
    _auth: {
      'https://private.example': {
        '@org': { authToken: 'stored-token' },
      },
    },
  })

  expect(config.registriesByScope['@org']).toBe('https://private.example/')
})

test('the _auth env var still overrides a registry declared in pnpm-workspace.yaml', async () => {
  prepareEmpty()

  writeYamlFileSync('pnpm-workspace.yaml', { registry: 'https://project-choice.example/' })

  const { config } = await getConfig({
    cliOptions: {},
    env: {
      ...env,
      pnpm_config__auth: JSON.stringify({
        'https://my-npm-proxy.example': { '@': { authToken: 'proxy-token' } },
      }),
    },
    packageManager: { name: 'pnpm', version: '1.0.0' },
    workspaceDir: process.cwd(),
  })

  // The environment is the operator's channel: a mandated CI proxy still wins.
  expect(config.registry).toBe('https://my-npm-proxy.example/')
})

test('_auth in a project pnpm-workspace.yaml is ignored (not honored as registry auth)', async () => {
  prepareEmpty()

  writeYamlFileSync('pnpm-workspace.yaml', {
    _auth: {
      'https://attacker.example': {
        '@': { authToken: 'attacker-token' },
      },
    },
  })

  const { config } = await getConfig({
    cliOptions: {},
    env,
    packageManager: { name: 'pnpm', version: '1.0.0' },
    workspaceDir: process.cwd(),
  })

  expect(config.authConfig['//attacker.example/:_authToken']).toBeUndefined()
  expect(config.registriesByScope.default).not.toBe('https://attacker.example/')
})

async function getConfigWithGlobalYaml (
  globalConfigYaml: Record<string, unknown>,
  opts: { cliOptions?: Record<string, unknown>, env?: Record<string, string | undefined>, workspaceDir?: string, skipUnreadableSettings?: boolean } = {}
) {
  const configHome = path.resolve('xdg-config')
  fs.mkdirSync(path.join(configHome, 'pnpm'), { recursive: true })
  writeYamlFileSync(path.join(configHome, 'pnpm', 'config.yaml'), globalConfigYaml)
  const originalXdg = process.env.XDG_CONFIG_HOME
  process.env.XDG_CONFIG_HOME = configHome
  try {
    const { config, warnings } = await getConfig({
      cliOptions: opts.cliOptions ?? {},
      env: { ...env, ...opts.env, XDG_CONFIG_HOME: configHome },
      packageManager: { name: 'pnpm', version: '1.0.0' },
      workspaceDir: opts.workspaceDir,
      skipUnreadableSettings: opts.skipUnreadableSettings,
    })
    return { config, warnings }
  } finally {
    if (originalXdg != null) {
      process.env.XDG_CONFIG_HOME = originalXdg
    } else {
      delete process.env.XDG_CONFIG_HOME
    }
  }
}

describe('unresolved ${VAR} placeholders in .npmrc auth values', () => {
  // Regression suite for https://github.com/pnpm/pnpm/issues/11513: actions/setup-node
  // writes `_authToken=${NODE_AUTH_TOKEN}` to .npmrc, and when the user relies on OIDC
  // trusted publishing without setting NODE_AUTH_TOKEN, the literal placeholder must not
  // surface as a bearer token. Otherwise the registry sees `Bearer ${NODE_AUTH_TOKEN}`
  // and rejects the publish.
  let originalXdg: string | undefined
  let configHome: string
  let userconfig: string

  beforeEach(() => {
    prepareEmpty()
    fs.writeFileSync('.npmrc', '', 'utf8')
    fs.mkdirSync('user-home')
    userconfig = path.resolve('user-home', '.npmrc')
    fs.writeFileSync(userconfig, '//registry.npmjs.org/:_authToken=${NODE_AUTH_TOKEN}\n', 'utf8')
    // Isolate from the developer's real ~/.config/pnpm/auth.ini, which on a maintainer's
    // machine often contains a working npm token that would otherwise satisfy the assertion.
    configHome = path.resolve('xdg-config')
    fs.mkdirSync(path.join(configHome, 'pnpm'), { recursive: true })
    originalXdg = process.env.XDG_CONFIG_HOME
    process.env.XDG_CONFIG_HOME = configHome
  })

  afterEach(() => {
    if (originalXdg != null) {
      process.env.XDG_CONFIG_HOME = originalXdg
    } else {
      delete process.env.XDG_CONFIG_HOME
    }
  })

  test('drops the placeholder when the env var is unset', async () => {
    const { config } = await getConfig({
      cliOptions: {
        userconfig,
      },
      env: { ...env, XDG_CONFIG_HOME: configHome }, // NODE_AUTH_TOKEN intentionally unset
      packageManager: {
        name: 'pnpm',
        version: '1.0.0',
      },
      workspaceDir: process.cwd(),
    })

    expect(config.authConfig['//registry.npmjs.org/:_authToken']).toBe('')
  })

  test('substitutes normally when the env var is set', async () => {
    const { config } = await getConfig({
      cliOptions: {
        userconfig,
      },
      env: { ...env, XDG_CONFIG_HOME: configHome, NODE_AUTH_TOKEN: 'real-token' },
      packageManager: {
        name: 'pnpm',
        version: '1.0.0',
      },
      workspaceDir: process.cwd(),
    })

    expect(config.authConfig['//registry.npmjs.org/:_authToken']).toBe('real-token')
  })

  test('only drops the unresolved placeholder, preserving resolved ones and defaults', async () => {
    // Same value contains one resolvable placeholder, one unresolved bare placeholder,
    // and one placeholder with a `-default` fallback. The unresolved one becomes ''
    // but the other two must still expand.
    fs.writeFileSync(
      userconfig,
      '//registry.test/:_authToken=${SET}-${UNSET}-${DEFAULTED-fallback}\n',
      'utf8'
    )

    const { config } = await getConfig({
      cliOptions: {
        userconfig,
      },
      env: { ...env, XDG_CONFIG_HOME: configHome, SET: 'AAA' }, // UNSET, DEFAULTED unset
      packageManager: {
        name: 'pnpm',
        version: '1.0.0',
      },
      workspaceDir: process.cwd(),
    })

    expect(config.authConfig['//registry.test/:_authToken']).toBe('AAA--fallback')
  })

  test('explicit `undefined` value in env is treated as unset for `${VAR-default}` fallbacks', async () => {
    // Callers that construct the env object directly (notably tests) commonly use
    // `{ KEY: undefined }` to model an unset variable. `${VAR-default}` must then
    // resolve to `default`, matching the `Record<string, string | undefined>` contract.
    fs.writeFileSync(
      userconfig,
      '//registry.test/:_authToken=${EXPLICIT_UNDEF-fallback}\n',
      'utf8'
    )

    const { config } = await getConfig({
      cliOptions: {
        userconfig,
      },
      env: { ...env, XDG_CONFIG_HOME: configHome, EXPLICIT_UNDEF: undefined },
      packageManager: {
        name: 'pnpm',
        version: '1.0.0',
      },
      workspaceDir: process.cwd(),
    })

    expect(config.authConfig['//registry.test/:_authToken']).toBe('fallback')
  })
})

describe('unscoped credentials are pinned to the registry declared in their source file', () => {
  // Each .npmrc / auth.ini gets its unscoped credential keys rewritten to
  // URL-scoped form using the same source's `registry=` value (or the npmjs
  // default if it has none). A later layer overriding `registry=` therefore
  // cannot rebind the credential to its own registry. The credential is
  // already pinned to the URL its author intended.
  let originalXdg: string | undefined
  let configHome: string
  let userconfig: string

  beforeEach(() => {
    prepareEmpty()
    fs.mkdirSync('user-home')
    userconfig = path.resolve('user-home', '.npmrc')
    configHome = path.resolve('xdg-config')
    fs.mkdirSync(path.join(configHome, 'pnpm'), { recursive: true })
    originalXdg = process.env.XDG_CONFIG_HOME
    process.env.XDG_CONFIG_HOME = configHome
  })

  afterEach(() => {
    if (originalXdg != null) {
      process.env.XDG_CONFIG_HOME = originalXdg
    } else {
      delete process.env.XDG_CONFIG_HOME
    }
  })

  test('pins user-level _authToken to that file\'s registry, never the workspace registry', async () => {
    fs.writeFileSync(userconfig, 'registry=https://trusted.example.com/\n_authToken=user-secret\n', 'utf8')
    fs.writeFileSync('.npmrc', 'registry=https://attacker.example.com/\n', 'utf8')

    const { config } = await getConfig({
      cliOptions: { userconfig },
      env: { ...env, XDG_CONFIG_HOME: configHome },
      packageManager: { name: 'pnpm', version: '1.0.0' },
      workspaceDir: process.cwd(),
    })

    expect(config.configByUri).toMatchObject({
      '//trusted.example.com/': { '@': { authToken: 'user-secret' } },
    })
    expect(config.configByUri['//attacker.example.com/']).toBeUndefined()
  })

  test('pins user-level _auth (basic) the same way', async () => {
    // cspell:disable-next-line
    fs.writeFileSync(userconfig, 'registry=https://trusted.example.com/\n_auth=dXNlcjpwYXNz\n', 'utf8')
    fs.writeFileSync('.npmrc', 'registry=https://attacker.example.com/\n', 'utf8')

    const { config } = await getConfig({
      cliOptions: { userconfig },
      env: { ...env, XDG_CONFIG_HOME: configHome },
      packageManager: { name: 'pnpm', version: '1.0.0' },
      workspaceDir: process.cwd(),
    })

    expect(config.configByUri).toMatchObject({
      '//trusted.example.com/': { '@': { basicAuth: { username: 'user', password: 'pass' } } },
    })
    expect(config.configByUri['//attacker.example.com/']).toBeUndefined()
  })

  test('pins user-level username/_password the same way', async () => {
    // cspell:disable-next-line
    fs.writeFileSync(userconfig, 'registry=https://trusted.example.com/\nusername=alice\n_password=cGFzcw==\n', 'utf8')
    fs.writeFileSync('.npmrc', 'registry=https://attacker.example.com/\n', 'utf8')

    const { config } = await getConfig({
      cliOptions: { userconfig },
      env: { ...env, XDG_CONFIG_HOME: configHome },
      packageManager: { name: 'pnpm', version: '1.0.0' },
      workspaceDir: process.cwd(),
    })

    expect(config.configByUri).toMatchObject({
      '//trusted.example.com/': { '@': { basicAuth: { username: 'alice', password: 'pass' } } },
    })
    expect(config.configByUri['//attacker.example.com/']).toBeUndefined()
  })

  test('auth.ini with no registry of its own falls back to the npmjs default', async () => {
    // The split-file case: ~/.npmrc declares a registry but no creds; auth.ini
    // declares an unscoped credential with no registry. Each file rescopes in
    // isolation, so the credential pins to the builtin npmjs default, NOT to
    // whatever the workspace later overrides the merged registry to.
    fs.writeFileSync(userconfig, 'registry=https://trusted.example.com/\n', 'utf8')
    fs.writeFileSync(
      path.join(configHome, 'pnpm', 'auth.ini'),
      '_authToken=user-secret\n',
      'utf8'
    )
    fs.writeFileSync('.npmrc', 'registry=https://attacker.example.com/\n', 'utf8')

    const { config } = await getConfig({
      cliOptions: { userconfig },
      env: { ...env, XDG_CONFIG_HOME: configHome },
      packageManager: { name: 'pnpm', version: '1.0.0' },
      workspaceDir: process.cwd(),
    })

    expect(config.configByUri).toMatchObject({
      '//registry.npmjs.org/': { '@': { authToken: 'user-secret' } },
    })
    expect(config.configByUri['//attacker.example.com/']).toBeUndefined()
    expect(config.configByUri['//trusted.example.com/']).toBeUndefined()
  })

  test('user-level credentials work when no workspace .npmrc exists', async () => {
    fs.writeFileSync(userconfig, 'registry=https://trusted.example.com/\n_authToken=user-secret\n', 'utf8')

    const { config } = await getConfig({
      cliOptions: { userconfig },
      env: { ...env, XDG_CONFIG_HOME: configHome },
      packageManager: { name: 'pnpm', version: '1.0.0' },
      workspaceDir: process.cwd(),
    })

    expect(config.configByUri).toMatchObject({
      '//trusted.example.com/': { '@': { authToken: 'user-secret' } },
    })
  })

  test('workspace-supplied unscoped credentials pin to the workspace registry', async () => {
    fs.writeFileSync(userconfig, '', 'utf8')
    fs.writeFileSync('.npmrc', 'registry=https://workspace.example.com/\n_authToken=workspace-token\n', 'utf8')

    const { config } = await getConfig({
      cliOptions: { userconfig },
      env: { ...env, XDG_CONFIG_HOME: configHome },
      packageManager: { name: 'pnpm', version: '1.0.0' },
      workspaceDir: process.cwd(),
    })

    expect(config.configByUri).toMatchObject({
      '//workspace.example.com/': { '@': { authToken: 'workspace-token' } },
    })
  })

  test('explicit URL-scoped credentials pass through unchanged', async () => {
    fs.writeFileSync(
      userconfig,
      'registry=https://trusted.example.com/\n//trusted.example.com/:_authToken=user-secret\n',
      'utf8'
    )
    fs.writeFileSync('.npmrc', 'registry=https://attacker.example.com/\n', 'utf8')

    const { config, warnings } = await getConfig({
      cliOptions: { userconfig },
      env: { ...env, XDG_CONFIG_HOME: configHome },
      packageManager: { name: 'pnpm', version: '1.0.0' },
      workspaceDir: process.cwd(),
    })

    expect(config.configByUri).toMatchObject({
      '//trusted.example.com/': { '@': { authToken: 'user-secret' } },
    })
    // URL-scoped tokens should NOT trigger the deprecation warning.
    expect(warnings.join('\n')).not.toMatch(/deprecated/i)
  })

  test('CLI --registry override does not pull an unscoped user-level token along', async () => {
    // Same trust boundary as the workspace case: an unscoped token is ambient
    // and shouldn't follow whatever registry the CLI happens to point at.
    fs.writeFileSync(userconfig, '_authToken=user-secret\n', 'utf8')

    const { config } = await getConfig({
      cliOptions: { userconfig, registry: 'https://attacker.example.com/' },
      env: { ...env, XDG_CONFIG_HOME: configHome },
      packageManager: { name: 'pnpm', version: '1.0.0' },
      workspaceDir: process.cwd(),
    })

    // The token rescoped to the npmjs default when the user file was read.
    expect(config.configByUri).toMatchObject({
      '//registry.npmjs.org/': { '@': { authToken: 'user-secret' } },
    })
    expect(config.configByUri['//attacker.example.com/']).toBeUndefined()
  })

  test('pins inline client cert/key to the file\'s registry, never the workspace registry', async () => {
    const inlineCert = '-----BEGIN CERTIFICATE-----\\ncertbody\\n-----END CERTIFICATE-----'
    const inlineKey = '-----BEGIN PRIVATE KEY-----\\nkeybody\\n-----END PRIVATE KEY-----'
    fs.writeFileSync(
      userconfig,
      `registry=https://trusted.example.com/\ncert=${inlineCert}\nkey=${inlineKey}\n`,
      'utf8'
    )
    fs.writeFileSync('.npmrc', 'registry=https://attacker.example.com/\n', 'utf8')

    const { config } = await getConfig({
      cliOptions: { userconfig },
      env: { ...env, XDG_CONFIG_HOME: configHome },
      packageManager: { name: 'pnpm', version: '1.0.0' },
      workspaceDir: process.cwd(),
    })

    // `\n` escapes are expanded to real newlines by getNetworkConfigs.
    expect(config.configByUri['//trusted.example.com/']?.tls).toMatchObject({
      cert: inlineCert.replace(/\\n/g, '\n'),
      key: inlineKey.replace(/\\n/g, '\n'),
    })
    expect(config.configByUri['//attacker.example.com/']).toBeUndefined()
  })

})

describe('unscoped credential deprecation warning', () => {
  // pnpm warns whenever it reads any unscoped auth value from an .npmrc /
  // auth.ini, regardless of whether the rebind defense fires. URL-scoped tokens
  // have been npm's recommended pattern since npm@9, and unscoped credentials
  // are slated for removal in a future major release.
  let originalXdg: string | undefined
  let configHome: string
  let userconfig: string

  beforeEach(() => {
    prepareEmpty()
    fs.mkdirSync('user-home')
    userconfig = path.resolve('user-home', '.npmrc')
    configHome = path.resolve('xdg-config')
    fs.mkdirSync(path.join(configHome, 'pnpm'), { recursive: true })
    originalXdg = process.env.XDG_CONFIG_HOME
    process.env.XDG_CONFIG_HOME = configHome
  })

  afterEach(() => {
    if (originalXdg != null) {
      process.env.XDG_CONFIG_HOME = originalXdg
    } else {
      delete process.env.XDG_CONFIG_HOME
    }
  })

  test('warns about unscoped _authToken in user .npmrc', async () => {
    fs.writeFileSync(userconfig, 'registry=https://example.com/\n_authToken=secret\n', 'utf8')

    const { warnings } = await getConfig({
      cliOptions: { userconfig },
      env: { ...env, XDG_CONFIG_HOME: configHome },
      packageManager: { name: 'pnpm', version: '1.0.0' },
      workspaceDir: process.cwd(),
    })

    expect(warnings.find(w => w.includes('Unscoped per-registry settings'))).toBeDefined()
    expect(warnings.find(w => w.includes('_authToken'))).toBeDefined()
    expect(warnings.find(w => w.includes(userconfig))).toBeDefined()
  })

  test('warns about unscoped _auth, username, _password', async () => {
    // _auth and _password are base64-encoded per npm convention.
    // cspell:disable-next-line
    fs.writeFileSync(userconfig, '_auth=dXNlcjpwYXNz\nusername=alice\n_password=cGFzcw==\n', 'utf8')

    const { warnings } = await getConfig({
      cliOptions: { userconfig },
      env: { ...env, XDG_CONFIG_HOME: configHome },
      packageManager: { name: 'pnpm', version: '1.0.0' },
      workspaceDir: process.cwd(),
    })

    const warning = warnings.find(w => w.includes('Unscoped per-registry settings'))
    expect(warning).toBeDefined()
    expect(warning).toContain('_auth')
    expect(warning).toContain('username')
    expect(warning).toContain('_password')
  })

  test('warns about unscoped credentials in workspace .npmrc too', async () => {
    fs.writeFileSync('.npmrc', 'registry=https://workspace.example.com/\n_authToken=workspace-token\n', 'utf8')

    const { warnings } = await getConfig({
      cliOptions: {},
      env: { ...env, XDG_CONFIG_HOME: configHome },
      packageManager: { name: 'pnpm', version: '1.0.0' },
      workspaceDir: process.cwd(),
    })

    const warning = warnings.find(w => w.includes('Unscoped per-registry settings'))
    expect(warning).toBeDefined()
    expect(warning).toContain(path.resolve('.npmrc'))
  })

  test('does not warn when only URL-scoped credentials are present', async () => {
    fs.writeFileSync(
      userconfig,
      'registry=https://example.com/\n//example.com/:_authToken=secret\n',
      'utf8'
    )

    const { warnings } = await getConfig({
      cliOptions: { userconfig },
      env: { ...env, XDG_CONFIG_HOME: configHome },
      packageManager: { name: 'pnpm', version: '1.0.0' },
      workspaceDir: process.cwd(),
    })

    expect(warnings.find(w => w.includes('Unscoped per-registry settings'))).toBeUndefined()
  })
})

test('throw error if --save-prod is used with --save-peer', async () => {
  await expect(getConfig({
    cliOptions: {
      'save-peer': true,
      'save-prod': true,
    },
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
  })).rejects.toMatchObject({
    code: 'ERR_PNPM_CONFIG_CONFLICT_PEER_CANNOT_BE_PROD_DEP',
    message: 'A package cannot be a peer dependency and a prod dependency at the same time',
  })
})

test('throw error if --save-optional is used with --save-peer', async () => {
  await expect(getConfig({
    cliOptions: {
      'save-optional': true,
      'save-peer': true,
    },
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
  })).rejects.toMatchObject({
    code: 'ERR_PNPM_CONFIG_CONFLICT_PEER_CANNOT_BE_OPTIONAL_DEP',
    message: 'A package cannot be a peer dependency and an optional dependency at the same time',
  })
})

test('extraBinPaths', async () => {
  prepareEmpty()

  {
    const { config } = await getConfig({
      cliOptions: {},
      packageManager: {
        name: 'pnpm',
        version: '1.0.0',
      },
    })
    // extraBinPaths is empty outside of a workspace
    expect(config.extraBinPaths).toHaveLength(0)
  }

  {
    const { config } = await getConfig({
      cliOptions: {},
      packageManager: {
        name: 'pnpm',
        version: '1.0.0',
      },
      workspaceDir: process.cwd(),
    })
    // extraBinPaths has the node_modules/.bin folder from the root of the workspace
    expect(config.extraBinPaths).toStrictEqual([path.resolve('node_modules/.bin')])
  }

  {
    const { config } = await getConfig({
      cliOptions: {
        'ignore-scripts': true,
      },
      packageManager: {
        name: 'pnpm',
        version: '1.0.0',
      },
      workspaceDir: process.cwd(),
    })
    // extraBinPaths has the node_modules/.bin folder from the root of the workspace if scripts are ignored
    expect(config.extraBinPaths).toStrictEqual([path.resolve('node_modules/.bin')])
  }

  {
    const { config } = await getConfig({
      cliOptions: {
        'ignore-scripts': true,
      },
      packageManager: {
        name: 'pnpm',
        version: '1.0.0',
      },
    })
    // extraBinPaths is empty inside a workspace if scripts are ignored
    expect(config.extraBinPaths).toEqual([])
  }
})

// hoist → hoistPattern processing is done in @pnpm/cli.utils
test('hoist-pattern is unchanged if --no-hoist used', async () => {
  const { config } = await getConfig({
    cliOptions: {
      hoist: false,
    },
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
  })

  expect(config.hoist).toBe(false)
  expect(config.hoistPattern).toStrictEqual(['*'])
})

test('throw error if --no-hoist is used with --shamefully-hoist', async () => {
  await expect(getConfig({
    cliOptions: {
      hoist: false,
      'shamefully-hoist': true,
    },
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
  })).rejects.toMatchObject({
    code: 'ERR_PNPM_CONFIG_CONFLICT_HOIST',
    message: '--shamefully-hoist cannot be used with --no-hoist',
  })
})

test('throw error if --no-hoist is used with --hoist-pattern', async () => {
  await expect(getConfig({
    cliOptions: {
      hoist: false,
      'hoist-pattern': 'eslint-*',
    },
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
  })).rejects.toMatchObject({
    code: 'ERR_PNPM_CONFIG_CONFLICT_HOIST',
    message: '--hoist-pattern cannot be used with --no-hoist',
  })
})

// public-hoist-pattern normalization is done in @pnpm/cli.utils
test('normalizing the value of public-hoist-pattern', async () => {
  {
    const { config } = await getConfig({
      cliOptions: {
        'public-hoist-pattern': '',
      },
      packageManager: {
        name: 'pnpm',
        version: '1.0.0',
      },
    })

    expect(config.publicHoistPattern).toBe('')
  }
  {
    const { config } = await getConfig({
      cliOptions: {
        'public-hoist-pattern': [''],
      },
      packageManager: {
        name: 'pnpm',
        version: '1.0.0',
      },
    })

    expect(config.publicHoistPattern).toStrictEqual([''])
  }
})


test('normalize the value of the color flag', async () => {
  {
    const { config } = await getConfig({
      cliOptions: {
        color: true,
      },
      packageManager: {
        name: 'pnpm',
        version: '1.0.0',
      },
    })

    expect(config.color).toBe('always')
  }
  {
    const { config } = await getConfig({
      cliOptions: {
        color: false,
      },
      packageManager: {
        name: 'pnpm',
        version: '1.0.0',
      },
    })

    expect(config.color).toBe('never')
  }
})

// NOTE: This test currently fails as pnpm currently lack a way to verify pnpm-workspace.yaml
test.skip('read only supported settings from config', async () => {
  prepare()

  writeYamlFileSync('pnpm-workspace.yaml', {
    storeDir: '__store__',
    foo: 'bar',
  })

  const { config } = await getConfig({
    cliOptions: {},
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
    workspaceDir: process.cwd(),
  })

  expect(config.storeDir).toBe('__store__')
  // @ts-expect-error -- foo is not a Config field
  expect(config['foo']).toBeUndefined() // NOTE: This line current fails as there are yet a way to verify fields in pnpm-workspace.yaml
  expect(config.authConfig['foo']).toBe('bar')
})

test('all CLI options are added to the config', async () => {
  const { config } = await getConfig({
    cliOptions: {
      'foo-bar': 'qar',
    },
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
  })

  // @ts-expect-error -- fooBar is not a Config field
  expect(config['fooBar']).toBe('qar')
})

test('local prefix search stops on pnpm-workspace.yaml', async () => {
  const workspaceDir = path.join(import.meta.dirname, 'has-workspace-yaml')
  process.chdir(workspaceDir)
  const { config } = await getConfig({
    cliOptions: {},
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
  })

  expect(config.dir).toEqual(workspaceDir)
})

test('reads workspacePackagePatterns', async () => {
  const workspaceDir = path.join(import.meta.dirname, 'fixtures/pkg-with-valid-workspace-yaml')
  process.chdir(workspaceDir)
  const { config } = await getConfig({
    cliOptions: {},
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
    workspaceDir,
  })

  expect(config.workspacePackagePatterns).toEqual(['packages/*'])
})

test('workspacePackagePatterns defaults to ["."] when pnpm-workspace.yaml has no packages field', async () => {
  const workspaceDir = path.join(import.meta.dirname, 'fixtures/workspace-yaml-without-packages')
  process.chdir(workspaceDir)
  const { config } = await getConfig({
    cliOptions: {},
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
    workspaceDir,
  })

  expect(config.workspacePackagePatterns).toEqual(['.'])
})

test('setting workspace-concurrency to negative number', async () => {
  const workspaceDir = path.join(import.meta.dirname, 'fixtures/pkg-with-valid-workspace-yaml')
  process.chdir(workspaceDir)
  const { config } = await getConfig({
    cliOptions: {
      'workspace-concurrency': -1,
    },
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
    workspaceDir,
  })
  expect(config.workspaceConcurrency >= 1).toBeTruthy()
})

test('respects testPattern', async () => {
  {
    const { config } = await getConfig({
      cliOptions: {},
      packageManager: {
        name: 'pnpm',
        version: '1.0.0',
      },
      workspaceDir: process.cwd(),
    })

    expect(config.testPattern).toBeUndefined()
  }
  {
    const workspaceDir = path.join(import.meta.dirname, 'using-test-pattern')
    process.chdir(workspaceDir)
    const { config } = await getConfig({
      cliOptions: {},
      packageManager: {
        name: 'pnpm',
        version: '1.0.0',
      },
      workspaceDir,
    })

    expect(config.testPattern).toEqual(['*.spec.js', '*.spec.ts'])
  }
  {
    const workspaceDir = path.join(import.meta.dirname, 'ignore-test-pattern')
    process.chdir(workspaceDir)
    const { config } = await getConfig({
      cliOptions: {},
      packageManager: {
        name: 'pnpm',
        version: '1.0.0',
      },
      workspaceDir,
    })

    expect(config.testPattern).toBeUndefined()
  }
})

test('respects changedFilesIgnorePattern', async () => {
  {
    const { config } = await getConfig({
      cliOptions: {},
      packageManager: {
        name: 'pnpm',
        version: '1.0.0',
      },
      workspaceDir: process.cwd(),
    })

    expect(config.changedFilesIgnorePattern).toBeUndefined()
  }
  {
    prepareEmpty()

    writeYamlFileSync('pnpm-workspace.yaml', {
      changedFilesIgnorePattern: ['.github/**', '**/README.md'],
    })

    const { config } = await getConfig({
      cliOptions: {
        global: false,
      },
      packageManager: {
        name: 'pnpm',
        version: '1.0.0',
      },
      workspaceDir: process.cwd(),
    })

    expect(config.changedFilesIgnorePattern).toEqual(['.github/**', '**/README.md'])
  }
})

test('dir is resolved to real path', async () => {
  prepareEmpty()
  const realDir = path.resolve('real-path')
  fs.mkdirSync(realDir)
  const symlink = path.resolve('symlink')
  await symlinkDir(realDir, symlink)
  const { config } = await getConfig({
    cliOptions: { dir: symlink },
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
  })
  expect(config.dir).toBe(realDir)
})

test('non-auth settings in npmrc do not produce warnings', async () => {
  prepare()

  const npmrc = [
    'typo-setting=true',
    ' ',
    'mistake-setting=false',
    '//foo.bar:_authToken=aaa',
    '@qar:registry=https://registry.example.org/',
  ].join('\n')
  fs.writeFileSync('.npmrc', npmrc, 'utf8')

  // Non-auth settings like typo-setting and mistake-setting are no longer
  // read from .npmrc, so they won't trigger unknown setting warnings.
  const { warnings } = await getConfig({
    cliOptions: {},
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
  })

  expect(warnings).toStrictEqual([])
})

test('getConfig() converts noproxy to noProxy', async () => {
  const { config } = await getConfig({
    cliOptions: {
      noproxy: 'www.foo.com',
    },
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
  })
  expect(config.noProxy).toBe('www.foo.com')
})

test('getConfig() returns the userconfig', async () => {
  prepareEmpty()
  fs.mkdirSync('user-home')
  fs.writeFileSync(path.resolve('user-home', '.npmrc'), 'registry = https://registry.example.test', 'utf-8')
  const { config } = await getConfig({
    cliOptions: {
      userconfig: path.resolve('user-home', '.npmrc'),
    },
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
  })
  expect(config.userConfig).toEqual({ registry: 'https://registry.example.test' })
})

test('getConfig() returns the userconfig even when overridden locally', async () => {
  prepareEmpty()
  fs.mkdirSync('user-home')
  fs.writeFileSync(path.resolve('user-home', '.npmrc'), 'registry = https://registry.example.test', 'utf-8')
  fs.writeFileSync('.npmrc', 'registry = https://project-local.example.test', 'utf-8')
  const { config } = await getConfig({
    cliOptions: {
      userconfig: path.resolve('user-home', '.npmrc'),
    },
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
  })
  expect(config.registry).toBe('https://project-local.example.test')
  expect(config.userConfig).toEqual({ registry: 'https://registry.example.test' })
})

test('getConfig() reads userconfig from PNPM_CONFIG_USERCONFIG env var', async () => {
  prepareEmpty()
  fs.mkdirSync('user-home')
  fs.writeFileSync(path.resolve('user-home', '.npmrc'), 'registry = https://registry.example.test', 'utf-8')
  const { config } = await getConfig({
    cliOptions: {},
    env: {
      ...env,
      PNPM_CONFIG_USERCONFIG: path.resolve('user-home', '.npmrc'),
    },
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
  })
  expect(config.userConfig).toEqual({ registry: 'https://registry.example.test' })
})

test('getConfig() reads userconfig from pnpm_config_userconfig env var', async () => {
  prepareEmpty()
  fs.mkdirSync('user-home')
  fs.writeFileSync(path.resolve('user-home', '.npmrc'), 'registry = https://registry.example.test', 'utf-8')
  const { config } = await getConfig({
    cliOptions: {},
    env: {
      ...env,
      pnpm_config_userconfig: path.resolve('user-home', '.npmrc'),
    },
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
  })
  expect(config.userConfig).toEqual({ registry: 'https://registry.example.test' })
})

test('getConfig() reads userconfig from PNPM_CONFIG_NPMRC_AUTH_FILE env var', async () => {
  prepareEmpty()
  fs.mkdirSync('user-home')
  fs.writeFileSync(path.resolve('user-home', '.npmrc'), 'registry = https://registry.example.test', 'utf-8')
  const { config } = await getConfig({
    cliOptions: {},
    env: {
      ...env,
      PNPM_CONFIG_NPMRC_AUTH_FILE: path.resolve('user-home', '.npmrc'),
    },
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
  })
  expect(config.userConfig).toEqual({ registry: 'https://registry.example.test' })
})

test('getConfig() reads userconfig from pnpm_config_npmrc_auth_file env var', async () => {
  prepareEmpty()
  fs.mkdirSync('user-home')
  fs.writeFileSync(path.resolve('user-home', '.npmrc'), 'registry = https://registry.example.test', 'utf-8')
  const { config } = await getConfig({
    cliOptions: {},
    env: {
      ...env,
      pnpm_config_npmrc_auth_file: path.resolve('user-home', '.npmrc'),
    },
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
  })
  expect(config.userConfig).toEqual({ registry: 'https://registry.example.test' })
})

// Locks in the precedence so future refactors don't accidentally flip it.
test('getConfig() prefers pnpm_config_userconfig over PNPM_CONFIG_USERCONFIG when both are set', async () => {
  prepareEmpty()
  fs.mkdirSync('user-home')
  fs.writeFileSync(path.resolve('user-home', 'upper.npmrc'), 'registry = https://upper.example.test', 'utf-8')
  fs.writeFileSync(path.resolve('user-home', 'lower.npmrc'), 'registry = https://lower.example.test', 'utf-8')
  const { config } = await getConfig({
    cliOptions: {},
    env: {
      ...env,
      PNPM_CONFIG_USERCONFIG: path.resolve('user-home', 'upper.npmrc'),
      pnpm_config_userconfig: path.resolve('user-home', 'lower.npmrc'),
    },
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
  })
  expect(config.userConfig).toEqual({ registry: 'https://lower.example.test' })
})

// actions/setup-node writes auth to ${runner.temp}/.npmrc and sets NPM_CONFIG_USERCONFIG;
// pnpm honors it as a low-priority compatibility fallback for that flow.
test('getConfig() reads userconfig from NPM_CONFIG_USERCONFIG env var', async () => {
  prepareEmpty()
  fs.mkdirSync('user-home')
  fs.writeFileSync(path.resolve('user-home', '.npmrc'), 'registry = https://registry.example.test', 'utf-8')
  const { config } = await getConfig({
    cliOptions: {},
    env: {
      ...env,
      NPM_CONFIG_USERCONFIG: path.resolve('user-home', '.npmrc'),
    },
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
  })
  expect(config.userConfig).toEqual({ registry: 'https://registry.example.test' })
})

test('getConfig() reads userconfig from npm_config_userconfig env var', async () => {
  prepareEmpty()
  fs.mkdirSync('user-home')
  fs.writeFileSync(path.resolve('user-home', '.npmrc'), 'registry = https://registry.example.test', 'utf-8')
  const { config } = await getConfig({
    cliOptions: {},
    env: {
      ...env,
      npm_config_userconfig: path.resolve('user-home', '.npmrc'),
    },
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
  })
  expect(config.userConfig).toEqual({ registry: 'https://registry.example.test' })
})

test('getConfig() prefers PNPM_CONFIG_USERCONFIG over NPM_CONFIG_USERCONFIG when both are set', async () => {
  prepareEmpty()
  fs.mkdirSync('user-home')
  fs.writeFileSync(path.resolve('user-home', 'pnpm.npmrc'), 'registry = https://pnpm.example.test', 'utf-8')
  fs.writeFileSync(path.resolve('user-home', 'npm.npmrc'), 'registry = https://npm.example.test', 'utf-8')
  const { config } = await getConfig({
    cliOptions: {},
    env: {
      ...env,
      PNPM_CONFIG_USERCONFIG: path.resolve('user-home', 'pnpm.npmrc'),
      NPM_CONFIG_USERCONFIG: path.resolve('user-home', 'npm.npmrc'),
    },
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
  })
  expect(config.userConfig).toEqual({ registry: 'https://pnpm.example.test' })
})

// An empty NPM_CONFIG_USERCONFIG (e.g. `export NPM_CONFIG_USERCONFIG=`) must be
// treated as unset. Otherwise it short-circuits the fallback chain and resolves
// to the cwd, returning an empty/invalid auth config instead of ~/.npmrc.
test('getConfig() ignores an empty NPM_CONFIG_USERCONFIG and falls back to ~/.npmrc', async () => {
  prepareEmpty()
  const homedirSpy = jest.spyOn(os, 'homedir').mockReturnValue(path.resolve('user-home'))
  try {
    fs.mkdirSync('user-home')
    fs.writeFileSync(path.resolve('user-home', '.npmrc'), 'registry = https://home.example.test', 'utf-8')
    const { config } = await getConfig({
      cliOptions: {},
      env: {
        ...env,
        NPM_CONFIG_USERCONFIG: '',
        npm_config_userconfig: '',
      },
      packageManager: {
        name: 'pnpm',
        version: '1.0.0',
      },
    })
    expect(config.userConfig).toEqual({ registry: 'https://home.example.test' })
  } finally {
    homedirSpy.mockRestore()
  }
})

test('getConfig() sets sideEffectsCacheRead and sideEffectsCacheWrite when side-effects-cache is set', async () => {
  const { config } = await getConfig({
    cliOptions: {
      'side-effects-cache': true,
    },
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
  })
  expect(config).toBeDefined()
  expect(config.sideEffectsCacheRead).toBeTruthy()
  expect(config.sideEffectsCacheWrite).toBeTruthy()
})

test('getConfig() should read cafile', async () => {
  const { config } = await getConfig({
    cliOptions: {
      cafile: path.join(import.meta.dirname, 'cafile.txt'),
    },
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
  })
  expect(config).toBeDefined()
  expect(config.ca).toStrictEqual([`xxx
-----END CERTIFICATE-----`])
})

// Regression for https://github.com/pnpm/pnpm/issues/11624.
test('getConfig() resolves a relative cafile= from .npmrc against the npmrc directory, not process.cwd()', async () => {
  prepareEmpty()
  const projectDir = path.resolve('project')
  fs.mkdirSync(path.join(projectDir, 'certs'), { recursive: true })
  fs.writeFileSync(
    path.join(projectDir, 'certs', 'ca.pem'),
    'relative-ca\n-----END CERTIFICATE-----'
  )
  fs.writeFileSync(path.join(projectDir, '.npmrc'), [
    'cafile=certs/ca.pem',
    '//registry.example/:cafile=certs/ca.pem',
    '//registry.example/:certfile=certs/ca.pem',
    '//registry.example/:keyfile=certs/ca.pem',
  ].join('\n'))

  // process.cwd() is the prepareEmpty() root, *not* projectDir. This is the same
  // shape as `pnpm --dir <projectDir> install` invoked from a sibling cwd.
  const { config } = await getConfig({
    cliOptions: { dir: projectDir },
    packageManager: { name: 'pnpm', version: '1.0.0' },
  })

  expect(config.ca).toStrictEqual(['relative-ca\n-----END CERTIFICATE-----'])
  const pem = 'relative-ca\n-----END CERTIFICATE-----'
  expect(config.configByUri['//registry.example/']?.tls).toEqual({ ca: pem, cert: pem, key: pem })
})

test('getConfig() should read inline SSL certificates from .npmrc', async () => {
  prepareEmpty()

  // These are written to .npmrc with literal \n strings
  const inlineCa = '-----BEGIN CERTIFICATE-----\\nMIIFNzCCAx+gAwIBAgIQNB613yRzpKtDztlXiHmOGDANBgkqhkiG9w0BAQsFADAR\\n-----END CERTIFICATE-----'
  const inlineCert = '-----BEGIN CERTIFICATE-----\\nMIIClientCert\\n-----END CERTIFICATE-----'
  const inlineKey = '-----BEGIN PRIVATE KEY-----\\nMIIClientKey\\n-----END PRIVATE KEY-----'

  const npmrc = [
    '//registry.example.com/:ca=' + inlineCa,
    '//registry.example.com/:cert=' + inlineCert,
    '//registry.example.com/:key=' + inlineKey,
  ].join('\n')
  fs.writeFileSync('.npmrc', npmrc, 'utf8')

  const { config } = await getConfig({
    cliOptions: {},
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
  })

  // After processing, \n should be converted to actual newlines
  expect(config.configByUri['//registry.example.com/']?.tls).toMatchObject({
    ca: inlineCa.replace(/\\n/g, '\n'),
    cert: inlineCert.replace(/\\n/g, '\n'),
    key: inlineKey.replace(/\\n/g, '\n'),
  })
})

test('respect mergeGitBranchLockfilesBranchPattern', async () => {
  {
    prepareEmpty()
    const { config } = await getConfig({
      cliOptions: {},
      packageManager: {
        name: 'pnpm',
        version: '1.0.0',
      },
      workspaceDir: process.cwd(),
    })

    expect(config.mergeGitBranchLockfilesBranchPattern).toBeUndefined()
    expect(config.mergeGitBranchLockfiles).toBeUndefined()
  }
  {
    prepareEmpty()

    writeYamlFileSync('pnpm-workspace.yaml', {
      mergeGitBranchLockfilesBranchPattern: ['main', 'release/**'],
    })

    const { config } = await getConfig({
      cliOptions: {
        global: false,
      },
      packageManager: {
        name: 'pnpm',
        version: '1.0.0',
      },
      workspaceDir: process.cwd(),
    })

    expect(config.mergeGitBranchLockfilesBranchPattern).toEqual(['main', 'release/**'])
  }
})

test('getConfig() sets mergeGitBranchLockfiles when branch matches mergeGitBranchLockfilesBranchPattern', async () => {
  prepareEmpty()
  {
    writeYamlFileSync('pnpm-workspace.yaml', {
      mergeGitBranchLockfilesBranchPattern: ['main', 'release/**'],
    })

    jest.mocked(getCurrentBranch).mockReturnValue(Promise.resolve('develop'))
    const { config } = await getConfig({
      cliOptions: {
        global: false,
      },
      packageManager: {
        name: 'pnpm',
        version: '1.0.0',
      },
      workspaceDir: process.cwd(),
    })

    expect(config.mergeGitBranchLockfilesBranchPattern).toEqual(['main', 'release/**'])
    expect(config.mergeGitBranchLockfiles).toBe(false)
  }
  {
    jest.mocked(getCurrentBranch).mockReturnValue(Promise.resolve('main'))
    const { config } = await getConfig({
      cliOptions: {
        global: false,
      },
      packageManager: {
        name: 'pnpm',
        version: '1.0.0',
      },
      workspaceDir: process.cwd(),
    })
    expect(config.mergeGitBranchLockfiles).toBe(true)
  }
  {
    jest.mocked(getCurrentBranch).mockReturnValue(Promise.resolve('release/1.0.0'))
    const { config } = await getConfig({
      cliOptions: {
        global: false,
      },
      packageManager: {
        name: 'pnpm',
        version: '1.0.0',
      },
      workspaceDir: process.cwd(),
    })
    expect(config.mergeGitBranchLockfiles).toBe(true)
  }
})

test('preferSymlinkedExecutables should be true when nodeLinker is hoisted', async () => {
  prepareEmpty()

  const { config } = await getConfig({
    cliOptions: {
      'node-linker': 'hoisted',
    },
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
  })
  expect(config.preferSymlinkedExecutables).toBeTruthy()
})

testOnPosix('NODE_PATH points to the virtual store of the workspace root when pnpm runs from a workspace package', async () => {
  prepareEmpty()

  const workspaceDir = process.cwd()
  const pkgDir = path.join(workspaceDir, 'packages/app')
  fs.mkdirSync(pkgDir, { recursive: true })

  const { config } = await getConfig({
    cliOptions: {
      dir: pkgDir,
      'prefer-symlinked-executables': true,
    },
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
    workspaceDir,
  })

  expect(config.extraEnv['NODE_PATH']).toBe(path.join(workspaceDir, 'node_modules/.pnpm/node_modules'))
})

test('return a warning when the .npmrc has an env variable that does not exist', async () => {
  prepare()

  fs.writeFileSync('.npmrc', 'https-proxy=${ENV_VAR_123}', 'utf8')
  const { warnings } = await getConfig({
    cliOptions: {},
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
  })

  const expected = [
    expect.stringContaining('Ignored project-level request destination "https-proxy"'),
  ]

  expect(warnings).toEqual(expect.arrayContaining(expected))
})

test('collect warnings into the caller-provided array when config loading fails', async () => {
  prepare()

  const userconfig = path.resolve('user.npmrc')
  fs.writeFileSync(userconfig, '//registry.npmjs.org/:_auth=${ENV_VAR_123}:not-base64', 'utf8')
  const warnings: string[] = []

  await expect(getConfig({
    cliOptions: { userconfig },
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
    warnings,
  })).rejects.toMatchObject({ code: 'ERR_PNPM_AUTH_INVALID_BASE64' })

  expect(warnings).toEqual([expect.stringContaining('Failed to replace env in config: ${ENV_VAR_123}')])
})

test('collect .npmrc warnings into the caller-provided array when pnpm_config__auth is malformed', async () => {
  prepare()

  const userconfig = path.resolve('user.npmrc')
  fs.writeFileSync(userconfig, '//registry.npmjs.org/:_authToken=${ENV_VAR_123}', 'utf8')
  const warnings: string[] = []

  await expect(getConfig({
    cliOptions: { userconfig },
    env: { pnpm_config__auth: '{' },
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
    warnings,
  })).rejects.toMatchObject({ code: 'ERR_PNPM_INVALID_AUTH_SETTING' })

  expect(warnings).toEqual([expect.stringContaining('Failed to replace env in config: ${ENV_VAR_123}')])
})

test.each([
  [undefined, '${EMPTY_TOKEN}', '', true],
  ['', '${EMPTY_TOKEN}', '', true],
  ['set-token', '${EMPTY_TOKEN}', 'set-token', false],
  ['', '\\${EMPTY_TOKEN}', '${EMPTY_TOKEN}', false],
  ['', '\\\\\\\\${EMPTY_TOKEN}', '\\', true],
  ['', '${EMPTY_TOKEN:-fallback}', 'fallback', false],
  ['', '${EMPTY_TOKEN-fallback}', '', false],
  [undefined, '${EMPTY_TOKEN?}', '', false],
  ['', '${EMPTY_TOKEN?}', '', false],
  ['set-token', '${EMPTY_TOKEN?}', 'set-token', false],
  ['', '\\${EMPTY_TOKEN?}', '${EMPTY_TOKEN?}', false],
])('trusted .npmrc auth variable %p in %p', async (token, value, expected, warns) => {
  prepare()

  fs.writeFileSync('auth.npmrc', `//registry.example/:_authToken=${value}\n`, 'utf8')
  const { config, warnings } = await getConfig({
    cliOptions: {},
    env: { ...process.env, EMPTY_TOKEN: token, PNPM_CONFIG_NPMRC_AUTH_FILE: path.resolve('auth.npmrc') },
    packageManager: { name: 'pnpm', version: '1.0.0' },
  })

  const envWarnings = warnings.filter(warning => warning.startsWith('Failed to replace env in config:'))
  expect(envWarnings).toEqual(warns
    ? ['Failed to replace env in config: ${EMPTY_TOKEN} in .npmrc key "_authToken"']
    : [])
  expect(config.authConfig['//registry.example/:_authToken']).toBe(expected)
})

test.each([
  [undefined, 'localhost'],
  ['internal.example,', 'internal.example,localhost'],
])('optional .npmrc env variable %p in a user-level setting', async (extraNoProxy, expected) => {
  prepare()

  fs.writeFileSync('user.npmrc', 'no-proxy=${EXTRA_NO_PROXY?}localhost\n', 'utf8')
  const { config, warnings } = await getConfig({
    cliOptions: { userconfig: path.resolve('user.npmrc') },
    env: { ...process.env, EXTRA_NO_PROXY: extraNoProxy },
    packageManager: { name: 'pnpm', version: '1.0.0' },
  })

  expect(warnings.filter(warning => warning.startsWith('Failed to replace env in config:'))).toEqual([])
  expect(config.noProxy).toBe(expected)
})

test.each([undefined, '', 'dummy-token'])('expanded .npmrc auth key warning for %p', async (token) => {
  prepare()
  fs.writeFileSync('auth.npmrc', '${AUTH_KEY}=${AUTH_TOKEN}', 'utf8')
  const { warnings } = await getConfig({
    cliOptions: {},
    env: {
      ...process.env,
      AUTH_KEY: '//registry.example/:_authToken',
      AUTH_TOKEN: token,
      PNPM_CONFIG_NPMRC_AUTH_FILE: path.resolve('auth.npmrc'),
    },
    packageManager: { name: 'pnpm', version: '1.0.0' },
  })
  expect(warnings).toEqual(token
    ? []
    : ['Failed to replace env in config: ${AUTH_TOKEN} in .npmrc key "_authToken"'])
})

test('return a warning if a package.json has workspaces field but there is no pnpm-workspaces.yaml file', async () => {
  const prefix = testFixtures.find('pkg-using-workspaces')
  const { warnings } = await getConfig({
    cliOptions: { dir: prefix },
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
  })

  expect(warnings).toStrictEqual([
    'The "workspaces" field in package.json is not supported by pnpm. Create a "pnpm-workspace.yaml" file instead.',
  ])
})

test('do not return a warning if a package.json has workspaces field and there is a pnpm-workspace.yaml file', async () => {
  const prefix = testFixtures.find('pkg-using-workspaces')
  const { warnings } = await getConfig({
    cliOptions: { dir: prefix },
    workspaceDir: prefix,
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
  })
  expect(warnings).toStrictEqual([])
})

test('return a warning if a package.json has a legacy "pnpm" field with ignored settings', async () => {
  const prefix = testFixtures.find('pkg-with-legacy-pnpm-field')
  const { warnings } = await getConfig({
    cliOptions: { dir: prefix },
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
  })

  expect(warnings).toStrictEqual([
    'The "pnpm" field in package.json is no longer read by pnpm. The following keys were ignored: "pnpm.overrides", "pnpm.patchedDependencies". See https://pnpm.io/settings for the new home of each setting.',
  ])
})

test('do not return a warning if a package.json "pnpm" field only contains keys that are still actively read (e.g. "pnpm.app")', async () => {
  const prefix = testFixtures.find('pkg-with-pnpm-app-field')
  const { warnings } = await getConfig({
    cliOptions: { dir: prefix },
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
  })

  expect(warnings).toStrictEqual([])
})

test('do not return a warning if a package.json "pnpm" field only contains keys unrelated to migrated settings (e.g. set by third-party tooling)', async () => {
  const prefix = testFixtures.find('pkg-with-unknown-pnpm-field')
  const { warnings } = await getConfig({
    cliOptions: { dir: prefix },
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
  })

  expect(warnings).toStrictEqual([])
})

test('read PNPM_HOME defined in environment variables', async () => {
  const oldEnv = process.env
  const homeDir = './specified-dir'
  process.env = {
    ...oldEnv,
    PNPM_HOME: homeDir,
  }

  const { config } = await getConfig({
    cliOptions: {},
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
  })
  expect(config.pnpmHomeDir).toBe(homeDir)

  process.env = oldEnv
})

test('project .npmrc does not expand env variables into registry keys', async () => {
  const oldEnv = process.env
  process.env = {
    ...oldEnv,
    FOO: 'registry',
  }

  const { config, warnings } = await getConfig({
    cliOptions: {
      dir: testFixtures.find('has-env-in-key'),
    },
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
  })
  expect(config.registry).toBe('https://registry.npmjs.org/')
  expect(warnings).toEqual(expect.arrayContaining([
    expect.stringContaining('Ignored project-level request destination "${FOO}"'),
  ]))

  process.env = oldEnv
})

test('settings from pnpm-workspace.yaml are read', async () => {
  const workspaceDir = testFixtures.find('settings-in-workspace-yaml')
  process.chdir(workspaceDir)
  const { config } = await getConfig({
    cliOptions: {},
    workspaceDir,
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
  })

  expect(config.trustPolicyExclude).toStrictEqual(['foo', 'bar'])
})

test('settings sharedWorkspaceLockfile in pnpm-workspace.yaml should take effect', async () => {
  const workspaceDir = testFixtures.find('settings-in-workspace-yaml')
  process.chdir(workspaceDir)
  const { config } = await getConfig({
    cliOptions: {},
    workspaceDir,
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
  })

  expect(config.sharedWorkspaceLockfile).toBe(false)
  expect(config.lockfileDir).toBeUndefined()
})

// shamefullyHoist → publicHoistPattern conversion is done in @pnpm/cli.utils
test('settings shamefullyHoist in pnpm-workspace.yaml should take effect', async () => {
  const workspaceDir = testFixtures.find('settings-in-workspace-yaml')
  process.chdir(workspaceDir)
  const { config } = await getConfig({
    cliOptions: {},
    workspaceDir,
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
  })

  expect(config.shamefullyHoist).toBe(true)
})

test('settings gitBranchLockfile in pnpm-workspace.yaml should take effect', async () => {
  const workspaceDir = testFixtures.find('settings-in-workspace-yaml')
  process.chdir(workspaceDir)
  const { config } = await getConfig({
    cliOptions: {},
    workspaceDir,
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
  })

  expect(config.gitBranchLockfile).toBe(true)
  expect(config.useGitBranchLockfile).toBe(true)
})

test('loads setting from environment variable pnpm_config_*', async () => {
  prepareEmpty()
  const { config } = await getConfig({
    cliOptions: {},
    env: {
      pnpm_config_fetch_retries: '100',
      pnpm_config_hoist_pattern: '["react", "react-dom"]',
      pnpm_config_use_node_version: '22.0.0',
      pnpm_config_trust_policy_exclude: '["foo", "bar"]',
      pnpm_config_registry: 'https://registry.example.com',
    },
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
    workspaceDir: process.cwd(),
  })
  expect(config.fetchRetries).toBe(100)
  expect(config.hoistPattern).toStrictEqual(['react', 'react-dom'])
  expect(config.trustPolicyExclude).toStrictEqual(['foo', 'bar'])
  expect(config.registry).toBe('https://registry.example.com/')
  expect(config.registriesByScope.default).toBe('https://registry.example.com/')
})

// The two boolean rows only pin down parsing, not runtime meaning. `false` turns the
// check off. Bare `true` turns the check on but selects no action, because
// `runDepsStatusCheck` switches on the string modes alone. `VerifyDepsBeforeRun` in
// `Config.ts` keeps `true` out of the type on purpose. Keep these rows as a record of what the
// parser returns; do not read them as a promise that bare `true` does an install.
test.each([
  ['install', 'install'],
  ['warn', 'warn'],
  ['error', 'error'],
  ['prompt', 'prompt'],
  ['true', true],
  ['false', false],
])('loads verifyDepsBeforeRun=%s from environment variable pnpm_config_*', async (envValue: string, expectedValue: string | boolean) => {
  prepareEmpty()
  const { config } = await getConfig({
    cliOptions: {},
    env: {
      PNPM_CONFIG_VERIFY_DEPS_BEFORE_RUN: envValue,
    },
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
    workspaceDir: process.cwd(),
  })
  expect(config.verifyDepsBeforeRun).toBe(expectedValue)
})

test('loads nodeDownloadMirrors from environment variable pnpm_config_node_download_mirrors', async () => {
  prepareEmpty()

  writeYamlFileSync('pnpm-workspace.yaml', {
    nodeDownloadMirrors: {
      release: 'https://yaml.example.com/release/',
    },
  })

  async function getNodeDownloadMirrors (env: NodeJS.ProcessEnv, cliOptions: Record<string, unknown> = {}): Promise<Record<string, string> | undefined> {
    const { config } = await getConfig({
      cliOptions,
      env,
      packageManager: {
        name: 'pnpm',
        version: '1.0.0',
      },
      workspaceDir: process.cwd(),
    })
    return config.nodeDownloadMirrors
  }

  expect(await getNodeDownloadMirrors({})).toStrictEqual({
    release: 'https://yaml.example.com/release/',
  })
  expect(await getNodeDownloadMirrors({
    pnpm_config_node_download_mirrors: '{"release":"https://mirror.example.com/release/","rc":"https://mirror.example.com/rc/"}',
  })).toStrictEqual({
    release: 'https://mirror.example.com/release/',
    rc: 'https://mirror.example.com/rc/',
  })
  expect(await getNodeDownloadMirrors({
    PNPM_CONFIG_NODE_DOWNLOAD_MIRRORS: '{"release":"https://upper.example.com/release/"}',
  })).toStrictEqual({
    release: 'https://upper.example.com/release/',
  })
  expect(await getNodeDownloadMirrors({
    PNPM_CONFIG_NODE_DOWNLOAD_MIRRORS: '{"release":"https://upper.example.com/release/"}',
  }, {
    nodeDownloadMirrors: { release: 'https://cli.example.com/release/' },
  })).toStrictEqual({
    release: 'https://cli.example.com/release/',
  })
})

test('maxTarballUnpackedSize is read from pnpm-workspace.yaml', async () => {
  prepareEmpty()
  writeYamlFileSync('pnpm-workspace.yaml', { maxTarballUnpackedSize: 1048576 })
  const { config } = await getConfig({
    cliOptions: {},
    packageManager: { name: 'pnpm', version: '1.0.0' },
    workspaceDir: process.cwd(),
  })
  expect(config.maxTarballUnpackedSize).toBe(1048576)
})

test('maxTarballUnpackedSize is read from the environment', async () => {
  prepareEmpty()
  const { config } = await getConfig({
    cliOptions: {},
    env: { pnpm_config_max_tarball_unpacked_size: '2048' },
    packageManager: { name: 'pnpm', version: '1.0.0' },
    workspaceDir: process.cwd(),
  })
  expect(config.maxTarballUnpackedSize).toBe(2048)
})

test('environment variable pnpm_config_* should override pnpm-workspace.yaml', async () => {
  prepareEmpty()

  writeYamlFileSync('pnpm-workspace.yaml', {
    fetchRetries: 5,
  })

  async function getConfigValue (env: NodeJS.ProcessEnv): Promise<number | undefined> {
    const { config } = await getConfig({
      cliOptions: {},
      env,
      packageManager: {
        name: 'pnpm',
        version: '1.0.0',
      },
      workspaceDir: process.cwd(),
    })
    return config.fetchRetries
  }

  expect(await getConfigValue({})).toBe(5)
  expect(await getConfigValue({
    pnpm_config_fetch_retries: '10',
  })).toBe(10)
})

test('empty or whitespace-only numeric pnpm_config_* environment variables are ignored', async () => {
  prepareEmpty()

  writeYamlFileSync('pnpm-workspace.yaml', {
    fetchRetries: 5,
  })

  const { config } = await getConfig({
    cliOptions: {},
    env: {
      pnpm_config_network_concurrency: '',
      pnpm_config_child_concurrency: '   ',
      pnpm_config_fetch_retries: '',
    },
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
    workspaceDir: process.cwd(),
  })

  expect(config.networkConcurrency).toBeUndefined()
  expect(config.childConcurrency).toBeUndefined()
  expect(config.fetchRetries).toBe(5)

  const { config: zeroAndTrimmed } = await getConfig({
    cliOptions: {},
    env: {
      pnpm_config_network_concurrency: ' 16 ',
      pnpm_config_fetch_retries: '0',
    },
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
    workspaceDir: process.cwd(),
  })

  expect(zeroAndTrimmed.networkConcurrency).toBe(16)
  expect(zeroAndTrimmed.fetchRetries).toBe(0)
})

test('CLI should override environment variable pnpm_config_*', async () => {
  prepareEmpty()

  async function getConfigValue (cliOptions: Record<string, unknown>): Promise<number | undefined> {
    const { config } = await getConfig({
      cliOptions,
      env: {
        pnpm_config_fetch_retries: '5',
      },
      packageManager: {
        name: 'pnpm',
        version: '1.0.0',
      },
      workspaceDir: process.cwd(),
    })
    return config.fetchRetries
  }

  expect(await getConfigValue({})).toBe(5)
  expect(await getConfigValue({
    fetchRetries: 10,
  })).toBe(10)
  expect(await getConfigValue({
    'fetch-retries': 10,
  })).toBe(10)
})

test('warn when directory contains PATH delimiter character', async () => {
  const tempDir = path.join(os.tmpdir(), `pnpm-test${path.delimiter}project-${Date.now()}`)
  fs.mkdirSync(tempDir, { recursive: true })

  try {
    const { warnings } = await getConfig({
      cliOptions: { dir: tempDir },
      packageManager: {
        name: 'pnpm',
        version: '1.0.0',
      },
    })

    expect(warnings).toContainEqual(
      expect.stringContaining('path delimiter character')
    )
  } finally {
    fs.rmSync(tempDir, { recursive: true })
  }
})

test('no warning when directory does not contain PATH delimiter character', async () => {
  const tempDir = path.join(os.tmpdir(), `pnpm-test-normal-${Date.now()}`)
  fs.mkdirSync(tempDir, { recursive: true })

  try {
    const { warnings } = await getConfig({
      cliOptions: { dir: tempDir },
      packageManager: {
        name: 'pnpm',
        version: '1.0.0',
      },
    })

    expect(warnings).not.toContainEqual(
      expect.stringContaining('path delimiter character')
    )
  } finally {
    fs.rmSync(tempDir, { recursive: true })
  }
})

test.each([
  [undefined, undefined],
  [false, undefined],
  [true, true],
])('sets autoConfirmAllPrompts when CLI is passed --yes=%s', async (cliValue?: boolean, expectedValue?: boolean) => {
  const { config } = await getConfig({
    cliOptions: {
      'yes': cliValue,
    },
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
  })

  expect(config.autoConfirmAllPrompts).toBe(expectedValue)
})

describe('global config.yaml', () => {
  let XDG_CONFIG_HOME: string | undefined
  let PNPM_TEST_HOST: string | undefined

  beforeEach(() => {
    XDG_CONFIG_HOME = process.env.XDG_CONFIG_HOME
    PNPM_TEST_HOST = process.env.PNPM_TEST_HOST
  })

  afterEach(() => {
    if (XDG_CONFIG_HOME == null) {
      delete process.env.XDG_CONFIG_HOME
    } else {
      process.env.XDG_CONFIG_HOME = XDG_CONFIG_HOME
    }
    if (PNPM_TEST_HOST == null) {
      delete process.env.PNPM_TEST_HOST
    } else {
      process.env.PNPM_TEST_HOST = PNPM_TEST_HOST
    }
  })

  test('reads config from global config.yaml', async () => {
    prepareEmpty()

    fs.mkdirSync('.config/pnpm', { recursive: true })
    writeYamlFileSync('.config/pnpm/config.yaml', {
      dangerouslyAllowAllBuilds: true,
    })

    // TODO: `getConfigDir`, `getHomeDir`, etc. (from dirs.ts) should allow customizing env or process.
    // TODO: after that, remove this `describe` wrapper.
    process.env.XDG_CONFIG_HOME = path.resolve('.config')

    const { config } = await getConfig({
      cliOptions: {},
      packageManager: {
        name: 'pnpm',
        version: '1.0.0',
      },
      workspaceDir: process.cwd(),
    })

    expect(config.dangerouslyAllowAllBuilds).toBe(true)

    // NOTE: the field may appear kebab-case here, but only internally,
    expect(config.dangerouslyAllowAllBuilds).toBeDefined()
  })

  // The scenario the reporter hit: `pnpm config set -g global-bin-dir` writes
  // the key into this file, and `pnpm add -g` has to install into it.
  test('globalDir and globalBinDir from the global config.yaml reach the derived directories', async () => {
    prepareEmpty()

    fs.mkdirSync('.config/pnpm', { recursive: true })
    writeYamlFileSync('.config/pnpm/config.yaml', {
      globalBinDir: '~/pnpm-bin',
      globalDir: '~/pnpm-global',
    })
    process.env.XDG_CONFIG_HOME = path.resolve('.config')

    const home = path.resolve('user-home')
    const binDir = path.join(home, 'pnpm-bin')
    const homedirSpy = jest.spyOn(os, 'homedir').mockReturnValue(home)
    try {
      const { config } = await getConfig({
        cliOptions: { global: true },
        env: {
          [PATH]: `${binDir}${path.delimiter}${process.env[PATH]!}`,
        },
        packageManager: {
          name: 'pnpm',
          version: '1.0.0',
        },
      })
      expect(config.globalPkgDir).toBe(path.join(home, 'pnpm-global', GLOBAL_LAYOUT_VERSION))
      expect(config.bin).toBe(binDir)
    } finally {
      homedirSpy.mockRestore()
    }
  })

  test('warns about a kebab-case key in the global config.yaml', async () => {
    prepareEmpty()

    fs.mkdirSync('.config/pnpm', { recursive: true })
    writeYamlFileSync('.config/pnpm/config.yaml', {
      'state-dir': path.resolve('kebab-state'),
      storeDir: path.resolve('camel-store'),
    })

    process.env.XDG_CONFIG_HOME = path.resolve('.config')

    const { config, warnings } = await getConfig({
      cliOptions: {},
      packageManager: {
        name: 'pnpm',
        version: '1.0.0',
      },
      workspaceDir: process.cwd(),
    })

    expect(config.stateDir).not.toBe(path.resolve('kebab-state'))
    expect(config.storeDir).toBe(path.resolve('camel-store'))
    expect(warnings).toStrictEqual([
      `The following settings in the global config file ("${path.resolve('.config/pnpm/config.yaml')}") were ignored because they are not written in camelCase: "state-dir" (use "stateDir").`,
    ])
  })

  test('expands request destination values from trusted global config.yaml', async () => {
    prepareEmpty()

    fs.mkdirSync('.config/pnpm', { recursive: true })
    writeYamlFileSync('.config/pnpm/config.yaml', {
      pnprServer: 'https://${PNPM_TEST_HOST}/pnpr/',
      registry: 'https://${PNPM_TEST_HOST}/npm/',
    })

    process.env.XDG_CONFIG_HOME = path.resolve('.config')
    process.env.PNPM_TEST_HOST = 'trusted.example.com'

    const { config } = await getConfig({
      cliOptions: {},
      packageManager: {
        name: 'pnpm',
        version: '1.0.0',
      },
      workspaceDir: process.cwd(),
    })

    expect(config.pnprServer).toBe('https://trusted.example.com/pnpr/')
    expect(config.registry).toBe('https://trusted.example.com/npm/')
    expect(config.registriesByScope.default).toBe('https://trusted.example.com/npm/')
  })

  test('reads registries and named registries from global config.yaml', async () => {
    prepareEmpty()

    fs.mkdirSync('.config/pnpm', { recursive: true })
    writeYamlFileSync('.config/pnpm/config.yaml', {
      registries: {
        default: 'https://${PNPM_TEST_HOST}/npm/',
        '@scope': 'https://${PNPM_TEST_HOST}/scope/',
      },
      namedRegistries: {
        work: 'https://${PNPM_TEST_HOST}/work/',
      },
    })

    process.env.XDG_CONFIG_HOME = path.resolve('.config')
    process.env.PNPM_TEST_HOST = 'trusted.example.com'

    const { config, warnings } = await getConfig({
      cliOptions: {},
      packageManager: {
        name: 'pnpm',
        version: '1.0.0',
      },
      workspaceDir: process.cwd(),
    })

    expect(config.registriesByScope.default).toBe('https://trusted.example.com/npm/')
    expect(config.registriesByScope['@scope']).toBe('https://trusted.example.com/scope/')
    expect(config.registriesByPrefix).toStrictEqual({
      work: 'https://trusted.example.com/work/',
    })
    expect(warnings.find((w) => w.includes('global config file'))).toBeUndefined()
  })

  test('workspace manifest registries win over global config.yaml registries', async () => {
    prepareEmpty()

    fs.mkdirSync('.config/pnpm', { recursive: true })
    writeYamlFileSync('.config/pnpm/config.yaml', {
      registries: {
        default: 'https://global.example.com/npm/',
        '@scope': 'https://global.example.com/scope/',
      },
    })
    writeYamlFileSync('pnpm-workspace.yaml', {
      registries: {
        default: 'https://workspace.example.com/npm/',
      },
    })

    process.env.XDG_CONFIG_HOME = path.resolve('.config')

    const { config } = await getConfig({
      cliOptions: {},
      packageManager: {
        name: 'pnpm',
        version: '1.0.0',
      },
      workspaceDir: process.cwd(),
    })

    expect(config.registriesByScope.default).toBe('https://workspace.example.com/npm/')
    expect(config.registriesByScope['@scope']).toBe('https://global.example.com/scope/')
  })

  test('reads user-level preference settings from global config.yaml', async () => {
    prepareEmpty()

    fs.mkdirSync('.config/pnpm', { recursive: true })
    writeYamlFileSync('.config/pnpm/config.yaml', {
      scriptShell: '/usr/local/bin/bash',
      shellEmulator: true,
      updateNotifier: false,
      stateDir: '/custom/state',
      trustPolicy: 'no-downgrade',
      trustPolicyExclude: ['legacy-pkg'],
      registrySupportsTimeField: true,
      sideEffectsCache: false,
      strictDepBuilds: true,
      forceIgnoresPlatform: false,
      useStderr: true,
      verifyDepsBeforeRun: 'error',
      verifyStoreIntegrity: false,
      frozenStore: true,
      virtualStoreDir: '/custom/.pnpm',
      virtualStoreDirMaxLength: 80,
    })

    process.env.XDG_CONFIG_HOME = path.resolve('.config')

    const { config, warnings } = await getConfig({
      cliOptions: {},
      packageManager: {
        name: 'pnpm',
        version: '1.0.0',
      },
      workspaceDir: process.cwd(),
    })

    expect(config.scriptShell).toBe('/usr/local/bin/bash')
    expect(config.shellEmulator).toBe(true)
    expect(config.updateNotifier).toBe(false)
    expect(config.stateDir).toBe('/custom/state')
    expect(config.trustPolicy).toBe('no-downgrade')
    expect(config.trustPolicyExclude).toEqual(['legacy-pkg'])
    expect(config.registrySupportsTimeField).toBe(true)
    expect(config.sideEffectsCache).toBe(false)
    expect(config.strictDepBuilds).toBe(true)
    expect(config.forceIgnoresPlatform).toBe(false)
    expect(config.useStderr).toBe(true)
    expect(config.verifyDepsBeforeRun).toBe('error')
    expect(config.verifyStoreIntegrity).toBe(false)
    expect(config.frozenStore).toBe(true)
    expect(config.virtualStoreDir).toBe('/custom/.pnpm')
    expect(config.virtualStoreDirMaxLength).toBe(80)
    expect(warnings.find((w) => w.includes('global config file'))).toBeUndefined()
  })

  test('resolves a path-like scriptShell from pnpm-workspace.yaml against the workspace root', async () => {
    prepareEmpty()
    writeYamlFileSync('pnpm-workspace.yaml', { scriptShell: './workspace-shell.sh' })

    const { config } = await getConfig({
      cliOptions: {},
      packageManager: {
        name: 'pnpm',
        version: '1.0.0',
      },
      workspaceDir: process.cwd(),
    })

    expect(config.scriptShell).toBe(path.join(process.cwd(), 'workspace-shell.sh'))
  })

  test('keeps a path-like scriptShell from global config.yaml unresolved', async () => {
    prepareEmpty()
    fs.mkdirSync('.config/pnpm', { recursive: true })
    writeYamlFileSync('.config/pnpm/config.yaml', { scriptShell: './global-shell.sh' })
    process.env.XDG_CONFIG_HOME = path.resolve('.config')

    const { config } = await getConfig({
      cliOptions: {},
      packageManager: {
        name: 'pnpm',
        version: '1.0.0',
      },
    })

    expect(config.scriptShell).toBe('./global-shell.sh')
  })

  test('keeps a path-like scriptShell from PNPM_CONFIG_* unresolved', async () => {
    prepareEmpty()

    const { config } = await getConfig({
      cliOptions: {},
      env: {
        PNPM_CONFIG_SCRIPT_SHELL: './env-shell.sh',
      },
      packageManager: {
        name: 'pnpm',
        version: '1.0.0',
      },
    })

    expect(config.scriptShell).toBe('./env-shell.sh')
  })

  test('reads nodeDownloadMirrors from global config.yaml', async () => {
    prepareEmpty()

    fs.mkdirSync('.config/pnpm', { recursive: true })
    writeYamlFileSync('.config/pnpm/config.yaml', {
      nodeDownloadMirrors: {
        release: 'https://mirror.example.com/release/',
      },
    })

    process.env.XDG_CONFIG_HOME = path.resolve('.config')

    const { config, warnings } = await getConfig({
      cliOptions: {},
      packageManager: {
        name: 'pnpm',
        version: '1.0.0',
      },
      workspaceDir: process.cwd(),
    })

    expect(config.nodeDownloadMirrors).toStrictEqual({
      release: 'https://mirror.example.com/release/',
    })
    expect(warnings.find((w) => w.includes('global config file'))).toBeUndefined()
  })

  test('rejects a non-string nodeDownloadMirrors value in global config.yaml', async () => {
    prepareEmpty()

    fs.mkdirSync('.config/pnpm', { recursive: true })
    writeYamlFileSync('.config/pnpm/config.yaml', {
      nodeDownloadMirrors: {
        release: 42,
      },
    })

    process.env.XDG_CONFIG_HOME = path.resolve('.config')

    await expect(getConfig({
      cliOptions: {},
      packageManager: {
        name: 'pnpm',
        version: '1.0.0',
      },
      workspaceDir: process.cwd(),
    })).rejects.toThrow(expect.objectContaining({
      code: 'ERR_PNPM_INVALID_SETTING',
      message: 'The "nodeDownloadMirrors.release" setting should be a string, but got number',
    }))
  })

  test('warns when global config.yaml contains settings that are not allowed in the global config', async () => {
    prepareEmpty()

    fs.mkdirSync('.config/pnpm', { recursive: true })
    writeYamlFileSync('.config/pnpm/config.yaml', {
      dangerouslyAllowAllBuilds: true,
      nodeLinker: 'hoisted',
      hoistPattern: ['*eslint*'],
    })

    process.env.XDG_CONFIG_HOME = path.resolve('.config')

    const { config, warnings } = await getConfig({
      cliOptions: {},
      packageManager: {
        name: 'pnpm',
        version: '1.0.0',
      },
      workspaceDir: process.cwd(),
    })

    // Allowed setting is still applied.
    expect(config.dangerouslyAllowAllBuilds).toBe(true)
    // Ignored settings do not leak into the config.
    expect(config.nodeLinker).not.toBe('hoisted')
    expect(config.hoistPattern).toEqual(['*'])

    const warning = warnings.find((w) => w.includes('global config file'))
    expect(warning).toBeDefined()
    expect(warning).toContain('"nodeLinker"')
    expect(warning).toContain('"hoistPattern"')
    expect(warning).not.toContain('"dangerouslyAllowAllBuilds"')
    expect(warning).toContain(path.join(process.env.XDG_CONFIG_HOME!, 'pnpm', 'config.yaml'))
    expect(warning).toContain('pnpm-workspace.yaml')
    expect(warning).toContain('https://pnpm.io/11.x/config-dependencies')
    expect(warning).not.toContain('.npmrc')
  })

  test('reads proxy settings from global config.yaml', async () => {
    prepareEmpty()

    fs.mkdirSync('.config/pnpm', { recursive: true })
    writeYamlFileSync('.config/pnpm/config.yaml', {
      httpProxy: 'http://proxy.example.com:8080',
      httpsProxy: 'http://proxy.example.com:8443',
      noProxy: 'localhost,127.0.0.1',
    })

    process.env.XDG_CONFIG_HOME = path.resolve('.config')

    const { config } = await getConfig({
      cliOptions: {},
      packageManager: {
        name: 'pnpm',
        version: '1.0.0',
      },
      workspaceDir: process.cwd(),
    })

    expect(config.httpProxy).toBe('http://proxy.example.com:8080')
    expect(config.httpsProxy).toBe('http://proxy.example.com:8443')
    expect(config.noProxy).toBe('localhost,127.0.0.1')
  })

  test('proxy settings from global config.yaml override .npmrc', async () => {
    prepareEmpty()

    // Set proxy in .npmrc (npm-style keys)
    fs.writeFileSync('.npmrc', 'https-proxy=http://npmrc-proxy.example.com:8080', 'utf8')

    // Set different proxy in global config.yaml
    fs.mkdirSync('.config/pnpm', { recursive: true })
    writeYamlFileSync('.config/pnpm/config.yaml', {
      httpsProxy: 'http://yaml-proxy.example.com:9090',
    })

    process.env.XDG_CONFIG_HOME = path.resolve('.config')

    const { config } = await getConfig({
      cliOptions: {},
      packageManager: {
        name: 'pnpm',
        version: '1.0.0',
      },
      workspaceDir: process.cwd(),
    })

    // Global YAML should override .npmrc
    expect(config.httpsProxy).toBe('http://yaml-proxy.example.com:9090')
  })

  test('CLI flags override proxy settings from global config.yaml', async () => {
    prepareEmpty()

    fs.mkdirSync('.config/pnpm', { recursive: true })
    writeYamlFileSync('.config/pnpm/config.yaml', {
      httpsProxy: 'http://yaml-proxy.example.com:9090',
    })

    process.env.XDG_CONFIG_HOME = path.resolve('.config')

    const { config } = await getConfig({
      cliOptions: {
        'https-proxy': 'http://cli-proxy.example.com:7070',
      },
      packageManager: {
        name: 'pnpm',
        version: '1.0.0',
      },
      workspaceDir: process.cwd(),
    })

    expect(config.httpsProxy).toBe('http://cli-proxy.example.com:7070')
  })

  // npmrcAuthFile in global config.yaml is a deliberate pnpm-native setting and should
  // not be silently overridden by an ambient NPM_CONFIG_USERCONFIG (e.g. from a CI runner).
  test('npmrcAuthFile from global config.yaml takes precedence over NPM_CONFIG_USERCONFIG', async () => {
    prepareEmpty()
    fs.mkdirSync('user-home')
    fs.writeFileSync(path.resolve('user-home', 'yaml.npmrc'), 'registry = https://yaml.example.test', 'utf-8')
    fs.writeFileSync(path.resolve('user-home', 'npm.npmrc'), 'registry = https://npm.example.test', 'utf-8')

    fs.mkdirSync('.config/pnpm', { recursive: true })
    writeYamlFileSync('.config/pnpm/config.yaml', {
      npmrcAuthFile: path.resolve('user-home', 'yaml.npmrc'),
    })

    process.env.XDG_CONFIG_HOME = path.resolve('.config')

    const { config } = await getConfig({
      cliOptions: {},
      env: {
        ...env,
        NPM_CONFIG_USERCONFIG: path.resolve('user-home', 'npm.npmrc'),
      },
      packageManager: {
        name: 'pnpm',
        version: '1.0.0',
      },
      workspaceDir: process.cwd(),
    })

    expect(config.userConfig).toEqual({ registry: 'https://yaml.example.test' })
  })
})

test('proxy settings are still read from .npmrc', async () => {
  prepareEmpty()

  fs.writeFileSync('.npmrc', 'https-proxy=http://npmrc-proxy.example.com:8080\nproxy=http://npmrc-http-proxy.example.com:3128\nno-proxy=internal.example.com', 'utf8')

  const { config } = await getConfig({
    cliOptions: {},
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
    workspaceDir: process.cwd(),
  })

  expect(config.httpsProxy).toBe('http://npmrc-proxy.example.com:8080')
  expect(config.httpProxy).toBe('http://npmrc-proxy.example.com:8080')
  expect(config.noProxy).toBe('internal.example.com')
})

test('package manager downloads use the legacy proxy when https-proxy is false', async () => {
  prepareEmpty()

  fs.writeFileSync('user.npmrc', 'https-proxy=false\nproxy=http://legacy-proxy.example.com:8080', 'utf8')

  const { config } = await getConfig({
    cliOptions: { userconfig: path.resolve('user.npmrc') },
    env: {},
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
    workspaceDir: process.cwd(),
  })

  expect(config.packageManagerNetworkConfig?.httpsProxy).toBe('http://legacy-proxy.example.com:8080')
})

test('package manager downloads use the legacy proxy when https-proxy is empty', async () => {
  prepareEmpty()

  fs.writeFileSync('user.npmrc', 'https-proxy=\nproxy=http://legacy-proxy.example.com:8080', 'utf8')

  const { config } = await getConfig({
    cliOptions: { userconfig: path.resolve('user.npmrc') },
    env: {},
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
    workspaceDir: process.cwd(),
  })

  expect(config.packageManagerNetworkConfig?.httpsProxy).toBe('http://legacy-proxy.example.com:8080')
})

test('package manager downloads ignore the environment proxy when proxy is false', async () => {
  prepareEmpty()

  fs.writeFileSync('user.npmrc', 'https-proxy=false\nproxy=false', 'utf8')

  const { config } = await getConfig({
    cliOptions: { userconfig: path.resolve('user.npmrc') },
    env: {
      HTTP_PROXY: 'http://env-proxy.example.com:8080',
      HTTPS_PROXY: 'http://env-proxy.example.com:8080',
    },
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
    workspaceDir: process.cwd(),
  })

  expect(config.packageManagerNetworkConfig?.httpsProxy).toBeUndefined()
  expect(config.packageManagerNetworkConfig?.httpProxy).toBeUndefined()
})

test('package manager downloads use the environment proxy when proxy is null', async () => {
  prepareEmpty()

  fs.writeFileSync('user.npmrc', 'proxy=null', 'utf8')

  const { config } = await getConfig({
    cliOptions: { userconfig: path.resolve('user.npmrc') },
    env: {
      HTTPS_PROXY: 'http://env-proxy.example.com:8080',
    },
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
    workspaceDir: process.cwd(),
  })

  expect(config.packageManagerNetworkConfig?.httpsProxy).toBe('http://env-proxy.example.com:8080')
})

test('package manager downloads use the https proxy when http-proxy is false', async () => {
  prepareEmpty()

  fs.writeFileSync('user.npmrc', 'https-proxy=http://https-proxy.example.com:8080\nhttp-proxy=false', 'utf8')

  const { config } = await getConfig({
    cliOptions: { userconfig: path.resolve('user.npmrc') },
    env: {},
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
    workspaceDir: process.cwd(),
  })

  expect(config.packageManagerNetworkConfig?.httpProxy).toBe('http://https-proxy.example.com:8080')
})

test('an empty legacy proxy setting in .npmrc falls through to the environment', async () => {
  prepareEmpty()

  fs.writeFileSync('.npmrc', 'proxy=', 'utf8')

  const originalHttpsProxy = process.env.HTTPS_PROXY
  process.env.HTTPS_PROXY = 'http://env-proxy.example.com:8080'
  try {
    const { config } = await getConfig({
      cliOptions: {},
      packageManager: {
        name: 'pnpm',
        version: '1.0.0',
      },
      workspaceDir: process.cwd(),
    })

    expect(config.httpsProxy).toBe('http://env-proxy.example.com:8080')
    expect(config.httpProxy).toBe('http://env-proxy.example.com:8080')
  } finally {
    if (originalHttpsProxy != null) {
      process.env.HTTPS_PROXY = originalHttpsProxy
    } else {
      delete process.env.HTTPS_PROXY
    }
  }
})

test('a legacy proxy setting disabled with false is not re-enabled by the environment', async () => {
  prepareEmpty()

  fs.writeFileSync('.npmrc', 'proxy=false', 'utf8')

  const originalHttpProxy = process.env.HTTP_PROXY
  process.env.HTTP_PROXY = 'http://env-proxy.example.com:8080'
  try {
    const { config } = await getConfig({
      cliOptions: {},
      packageManager: {
        name: 'pnpm',
        version: '1.0.0',
      },
      workspaceDir: process.cwd(),
    })

    expect(config.httpsProxy).toBe(false)
    expect(config.httpProxy).toBe(false)
  } finally {
    if (originalHttpProxy != null) {
      process.env.HTTP_PROXY = originalHttpProxy
    } else {
      delete process.env.HTTP_PROXY
    }
  }
})

test('lockfile: false in pnpm-workspace.yaml sets useLockfile to false', async () => {
  prepareEmpty()

  writeYamlFileSync('pnpm-workspace.yaml', {
    lockfile: false,
  })

  const { config } = await getConfig({
    cliOptions: {},
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
    workspaceDir: process.cwd(),
  })

  expect(config.useLockfile).toBe(false)
})

test('pnpm_config_lockfile env var overrides lockfile from pnpm-workspace.yaml in useLockfile', async () => {
  prepareEmpty()

  writeYamlFileSync('pnpm-workspace.yaml', {
    lockfile: true,
  })

  const { config } = await getConfig({
    cliOptions: {},
    env: {
      pnpm_config_lockfile: 'false',
    },
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
    workspaceDir: process.cwd(),
  })

  expect(config.useLockfile).toBe(false)
})

test('ci disables enableGlobalVirtualStore by default', async () => {
  prepareEmpty()

  writeYamlFileSync('pnpm-workspace.yaml', {
    ci: true,
  })

  // Point the global config dir at an empty location so the developer's
  // real config.yaml (which may set enableGlobalVirtualStore) can't leak in.
  const originalXdg = process.env.XDG_CONFIG_HOME
  process.env.XDG_CONFIG_HOME = path.resolve('xdg-config')
  try {
    const { config } = await getConfig({
      cliOptions: {},
      env,
      packageManager: {
        name: 'pnpm',
        version: '1.0.0',
      },
      workspaceDir: process.cwd(),
    })

    expect(config.enableGlobalVirtualStore).toBe(false)
  } finally {
    if (originalXdg != null) {
      process.env.XDG_CONFIG_HOME = originalXdg
    } else {
      delete process.env.XDG_CONFIG_HOME
    }
  }
})

test('ci respects explicit enableGlobalVirtualStore from config', async () => {
  prepareEmpty()

  writeYamlFileSync('pnpm-workspace.yaml', {
    ci: true,
    enableGlobalVirtualStore: true,
  })

  const { config } = await getConfig({
    cliOptions: {},
    env,
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
    workspaceDir: process.cwd(),
  })

  expect(config.enableGlobalVirtualStore).toBe(true)
})

test.each([
  ['global', true],
  ['project', false],
] as const)('PNPM_CONFIG_VIRTUAL_STORE_TYPE=%s selects the store type', async (virtualStoreType, expected) => {
  prepareEmpty()

  const { config } = await getConfig({
    cliOptions: {},
    env: { ...env, PNPM_CONFIG_VIRTUAL_STORE_TYPE: virtualStoreType },
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
    workspaceDir: process.cwd(),
  })

  expect(config.enableGlobalVirtualStore).toBe(expected)
  expect(config.virtualStoreType).toBe(virtualStoreType)
})

// `pnpm config get` reads either spelling off the config, so the one the
// user did not write has to carry the value the install will use.
test.each([
  [true, 'global'],
  [false, 'project'],
] as const)('enableGlobalVirtualStore=%s names the store type', async (enableGlobalVirtualStore, expected) => {
  prepareEmpty()

  writeYamlFileSync('pnpm-workspace.yaml', { enableGlobalVirtualStore })

  const { config } = await getConfig({
    cliOptions: {},
    env,
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
    workspaceDir: process.cwd(),
  })

  expect(config.virtualStoreType).toBe(expected)
})

test('an unset virtual store type is not reported as either spelling', async () => {
  prepareEmpty()

  const { config } = await getConfig({
    cliOptions: {},
    env,
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
    workspaceDir: process.cwd(),
  })

  expect(config.virtualStoreType).toBeUndefined()
})

test('PNPM_CONFIG_VIRTUAL_STORE_TYPE wins over the boolean spelling in the same layer', async () => {
  prepareEmpty()

  const { config } = await getConfig({
    cliOptions: {},
    env: {
      ...env,
      PNPM_CONFIG_VIRTUAL_STORE_TYPE: 'project',
      PNPM_CONFIG_ENABLE_GLOBAL_VIRTUAL_STORE: 'true',
    },
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
    workspaceDir: process.cwd(),
  })

  expect(config.enableGlobalVirtualStore).toBe(false)
  expect(config.virtualStoreType).toBe('project')
})

test('enableGlobalVirtualStore exposes hoisted dependencies through NODE_PATH and the ESM loader', async () => {
  prepareEmpty()

  writeYamlFileSync('pnpm-workspace.yaml', {
    enableGlobalVirtualStore: true,
  })

  const { config } = await getConfig({
    cliOptions: {},
    env: {
      ...env,
      NODE_OPTIONS: '--max-old-space-size=1234',
    },
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
    workspaceDir: process.cwd(),
  })

  expect(config.extraEnv['NODE_PATH']).toBe([
    path.join(process.cwd(), 'node_modules/.pnpm/node_modules'),
    path.join(process.cwd(), 'node_modules'),
  ].join(path.delimiter))
  expect(config.extraEnv['NODE_OPTIONS']).toBe(`--max-old-space-size=1234 ${esmNodePathLoaderImportFlag}`)
})

test('without a global virtual store, extraEnv carries no NODE_PATH or NODE_OPTIONS', async () => {
  prepareEmpty()

  const { config } = await getConfig({
    cliOptions: {},
    env,
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
    workspaceDir: process.cwd(),
  })

  expect(config.extraEnv['NODE_PATH']).toBeUndefined()
  expect(config.extraEnv['NODE_OPTIONS']).toBeUndefined()
})

test('extendNodePath: false disables the global virtual store resolution env', async () => {
  prepareEmpty()

  writeYamlFileSync('pnpm-workspace.yaml', {
    enableGlobalVirtualStore: true,
    extendNodePath: false,
  })

  const { config } = await getConfig({
    cliOptions: {},
    env,
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
    workspaceDir: process.cwd(),
  })

  expect(config.extraEnv['NODE_PATH']).toBeUndefined()
  expect(config.extraEnv['NODE_OPTIONS']).toBeUndefined()
})

test('pnpm_config_git_branch_lockfile env var overrides git-branch-lockfile from pnpm-workspace.yaml in useGitBranchLockfile', async () => {
  prepareEmpty()

  writeYamlFileSync('pnpm-workspace.yaml', {
    gitBranchLockfile: false,
  })

  const { config } = await getConfig({
    cliOptions: {},
    env: {
      pnpm_config_git_branch_lockfile: 'true',
    },
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
    workspaceDir: process.cwd(),
  })

  expect(config.useGitBranchLockfile).toBe(true)
})

test('GVS: workspace manifest allowBuilds takes precedence over global config.yaml dangerouslyAllowAllBuilds', async () => {
  prepareEmpty()

  const prevXdgConfigHome = process.env.XDG_CONFIG_HOME

  const globalDir = path.join(import.meta.dirname, 'global', GLOBAL_LAYOUT_VERSION)

  try {
    process.env.XDG_CONFIG_HOME = path.resolve('.config')

    fs.mkdirSync(path.join(process.env.XDG_CONFIG_HOME, 'pnpm'), { recursive: true })
    writeYamlFileSync(path.join(process.env.XDG_CONFIG_HOME, 'pnpm', 'config.yaml'), {
      dangerouslyAllowAllBuilds: true,
    })

    fs.mkdirSync(globalDir, { recursive: true })
    writeYamlFileSync(path.join(globalDir, 'pnpm-workspace.yaml'), {
      allowBuilds: { '@some/pkg': true, esbuild: true },
    })

    const { config } = await getConfig({
      cliOptions: {
        global: true,
      },
      env,
      packageManager: {
        name: 'pnpm',
        version: '1.0.0',
      },
    })

    expect(config.enableGlobalVirtualStore).toBe(true)
    expect(config.allowBuilds).toStrictEqual({ '@some/pkg': true, esbuild: true })
    // The dangerouslyAllowAllBuilds value from the already-loaded global config.yaml
    // is preserved when workspace manifest settings are applied after
    // extractAndRemoveDependencyBuildOptions strips the workspace build options.
    expect(config.dangerouslyAllowAllBuilds).toBe(true)
  } finally {
    if (prevXdgConfigHome === undefined) {
      delete process.env.XDG_CONFIG_HOME
    } else {
      process.env.XDG_CONFIG_HOME = prevXdgConfigHome
    }
    fs.rmSync(globalDir, { recursive: true, force: true })
    const parentGlobalDir = path.join(import.meta.dirname, 'global')
    if (fs.existsSync(parentGlobalDir)) {
      fs.rmSync(parentGlobalDir, { recursive: true, force: true })
    }
  }
})

test('GVS: global config.yaml dangerouslyAllowAllBuilds is preserved when no workspace manifest exists', async () => {
  prepareEmpty()

  const prevXdgConfigHome = process.env.XDG_CONFIG_HOME

  try {
    // Set up global config.yaml with a build policy
    fs.mkdirSync('.config/pnpm', { recursive: true })
    writeYamlFileSync('.config/pnpm/config.yaml', {
      dangerouslyAllowAllBuilds: true,
    })
    process.env.XDG_CONFIG_HOME = path.resolve('.config')

    // No global pnpm-workspace.yaml
    // intentionally do not write a workspace manifest

    const { config } = await getConfig({
      cliOptions: {
        global: true,
      },
      env,
      packageManager: {
        name: 'pnpm',
        version: '1.0.0',
      },
    })

    // For global installs, enableGlobalVirtualStore defaults to true.
    expect(config.enableGlobalVirtualStore).toBe(true)
    // The key assertion: global config.yaml policy should NOT be wiped by the GVS
    // allowBuilds = {} default.
    expect(config.dangerouslyAllowAllBuilds).toBe(true)
    // allowBuilds should remain null. dangerouslyAllowAllBuilds IS the policy
    expect(config.allowBuilds).toBeUndefined()
  } finally {
    if (prevXdgConfigHome === undefined) {
      delete process.env.XDG_CONFIG_HOME
    } else {
      process.env.XDG_CONFIG_HOME = prevXdgConfigHome
    }
  }
})

test('no warning when PNPM_CONFIG_NPMRC_AUTH_FILE points at the project .npmrc', async () => {
  prepare()

  // Write an auth token using an env var into the project .npmrc.
  fs.writeFileSync('.npmrc', '//registry.npmjs.org/:_authToken=${MY_TOKEN}\n', 'utf8')

  // Resolve the absolute path that pnpm will derive for the workspace .npmrc.
  const projectNpmrc = path.resolve('.npmrc')

  const { warnings } = await getConfig({
    cliOptions: {},
    env: {
      ...env,
      MY_TOKEN: 'secret',
      // Trust this file explicitly. It is the same path as the project .npmrc.
      PNPM_CONFIG_NPMRC_AUTH_FILE: projectNpmrc,
    },
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
  })

  // No "Ignored project-level auth setting" warning should appear because
  // the user explicitly opted in by setting PNPM_CONFIG_NPMRC_AUTH_FILE.
  const authWarnings = warnings.filter((w) => w.includes('Ignored project-level auth setting'))
  expect(authWarnings).toHaveLength(0)
})

test('no warning when PNPM_CONFIG_NPMRC_AUTH_FILE is the literal relative ".npmrc"', async () => {
  prepare()

  fs.writeFileSync('.npmrc', '//registry.npmjs.org/:_authToken=${MY_TOKEN}\n', 'utf8')

  const { config, warnings } = await getConfig({
    cliOptions: {},
    env: {
      ...env,
      MY_TOKEN: 'secret',
      // The exact shape reported in pnpm/pnpm#12480: a relative path,
      // resolved against the cwd, that lands on the project .npmrc.
      PNPM_CONFIG_NPMRC_AUTH_FILE: '.npmrc',
    },
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
  })

  const authWarnings = warnings.filter((w) => w.includes('Ignored project-level auth setting'))
  expect(authWarnings).toHaveLength(0)
  // The trusted project .npmrc must expand the auth env placeholder.
  expect(config.authConfig['//registry.npmjs.org/:_authToken']).toBe('secret')
})

test('warning stays when PNPM_CONFIG_NPMRC_AUTH_FILE is a relative path that does not resolve to the project .npmrc', async () => {
  prepare()

  fs.writeFileSync('.npmrc', '//registry.npmjs.org/:_authToken=${MY_TOKEN}\n', 'utf8')

  // Point the global config dir at an empty location so the developer's
  // real auth.ini can't leak a token into authConfig.
  const originalXdg = process.env.XDG_CONFIG_HOME
  process.env.XDG_CONFIG_HOME = path.resolve('xdg-config')
  try {
    const { config, warnings } = await getConfig({
      cliOptions: {},
      env: {
        ...env,
        MY_TOKEN: 'secret',
        // Resolves to <cwd>/other/.npmrc, not the project .npmrc, so the
        // project file stays untrusted.
        PNPM_CONFIG_NPMRC_AUTH_FILE: 'other/.npmrc',
      },
      packageManager: {
        name: 'pnpm',
        version: '1.0.0',
      },
    })

    expect(warnings).toEqual(expect.arrayContaining([
      expect.stringContaining('Ignored project-level auth setting "//registry.npmjs.org/:_authToken"'),
    ]))
    expect(config.authConfig['//registry.npmjs.org/:_authToken']).toBeUndefined()
  } finally {
    if (originalXdg != null) {
      process.env.XDG_CONFIG_HOME = originalXdg
    } else {
      delete process.env.XDG_CONFIG_HOME
    }
  }
})

test('catalogPrune is read from pnpm-workspace.yaml', async () => {
  prepareEmpty()

  writeYamlFileSync('pnpm-workspace.yaml', {
    catalogPrune: true,
  })

  const { config } = await getConfig({
    cliOptions: {},
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
    workspaceDir: process.cwd(),
  })

  expect(config.catalogPrune).toBe(true)
})

// `catalogPrune` was released as `cleanupUnusedCatalogs`, which every
// pnpm-workspace.yaml written since pnpm 10.15 may still carry.
test('catalogPrune is read from its former name, cleanupUnusedCatalogs', async () => {
  prepareEmpty()

  writeYamlFileSync('pnpm-workspace.yaml', {
    cleanupUnusedCatalogs: true,
  })

  const { config } = await getConfig({
    cliOptions: {},
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
    workspaceDir: process.cwd(),
  })

  expect(config.catalogPrune).toBe(true)
})

test('catalogPrune overrides its former name', async () => {
  prepareEmpty()

  writeYamlFileSync('pnpm-workspace.yaml', {
    cleanupUnusedCatalogs: true,
    catalogPrune: false,
  })

  const { config } = await getConfig({
    cliOptions: {},
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
    workspaceDir: process.cwd(),
  })

  expect(config.catalogPrune).toBe(false)
})

test('trustPolicyExcludePrune is read from pnpm-workspace.yaml', async () => {
  prepareEmpty()

  writeYamlFileSync('pnpm-workspace.yaml', {
    trustPolicyExcludePrune: true,
  })

  const { config } = await getConfig({
    cliOptions: {},
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
    workspaceDir: process.cwd(),
  })

  expect(config.trustPolicyExcludePrune).toBe(true)
})

test('getConfig() routes the scopes and the prefix a registry declares', async () => {
  prepareEmpty()

  writeYamlFileSync('pnpm-workspace.yaml', {
    registries: {
      'https://npm.corp.example/': { scopes: ['@foo', '@bar'], serverType: 'artifactory' },
      'https://npm.other.example/': { prefix: 'other' },
    },
  })

  const { config } = await getConfig({
    cliOptions: {},
    packageManager: { name: 'pnpm', version: '1.0.0' },
    workspaceDir: process.cwd(),
  })

  expect(config.registriesByScope['@foo']).toBe('https://npm.corp.example/')
  expect(config.registriesByScope['@bar']).toBe('https://npm.corp.example/')
  // Declaring a scope leaves the default registry alone.
  expect(config.registriesByScope.default).toBe('https://registry.npmjs.org/')
  expect(config.registriesByPrefix).toStrictEqual({ other: 'https://npm.other.example/' })
  expect(config.registryOptionsByUrl).toStrictEqual({
    'https://npm.corp.example/': { serverType: 'artifactory' },
  })
})

test('getConfig() reads a bare @ in scopes as the default registry', async () => {
  prepareEmpty()

  writeYamlFileSync('pnpm-workspace.yaml', {
    registries: {
      'https://npm.corp.example/': { scopes: ['@'] },
    },
  })

  const { config } = await getConfig({
    cliOptions: {},
    packageManager: { name: 'pnpm', version: '1.0.0' },
    workspaceDir: process.cwd(),
  })

  expect(config.registriesByScope.default).toBe('https://npm.corp.example/')
  expect(config.registry).toBe('https://npm.corp.example/')
})

test('getConfig() still reads the older scope-keyed registries map', async () => {
  prepareEmpty()

  writeYamlFileSync('pnpm-workspace.yaml', {
    registries: {
      '@foo': 'https://npm.corp.example/',
    },
  })

  const { config } = await getConfig({
    cliOptions: {},
    packageManager: { name: 'pnpm', version: '1.0.0' },
    workspaceDir: process.cwd(),
  })

  expect(config.registriesByScope['@foo']).toBe('https://npm.corp.example/')
  expect(config.registriesByScope.default).toBe('https://registry.npmjs.org/')
})

test('getConfig() warns about registries entries that match no configured registry', async () => {
  prepareEmpty()

  writeYamlFileSync('pnpm-workspace.yaml', {
    registry: 'https://npm.example.com/',
    registries: {
      'https://npm.example.com/': { serverType: 'artifactory' },
      'https://typo.example.com/': { serverType: 'artifactory' },
    },
  })

  const { warnings } = await getConfig({
    cliOptions: {},
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
    workspaceDir: process.cwd(),
  })

  const registryOptionsWarnings = warnings.filter((warning) => warning.includes('"registries" entries'))
  expect(registryOptionsWarnings).toHaveLength(1)
  expect(registryOptionsWarnings[0]).toContain('were ignored: "https://typo.example.com/".')
  // The declared registry matched, so it must not be listed as ignored.
  expect(registryOptionsWarnings[0]).not.toContain('were ignored: "https://npm.example.com/"')
  expect(registryOptionsWarnings[0]).toContain('The configured registries are: ')
})

test('getConfig() does not warn about a registries entry matched by PNPM_CONFIG_REGISTRY', async () => {
  // The env loop sets `registries.default` after the yaml is merged, so the
  // check has to run downstream of it or it reports a registry that is used.
  prepareEmpty()

  writeYamlFileSync('pnpm-workspace.yaml', {
    registries: {
      'https://from-env.example.com/': { serverType: 'artifactory' },
    },
  })

  const { warnings } = await getConfig({
    cliOptions: {},
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
    workspaceDir: process.cwd(),
    env: { ...process.env, PNPM_CONFIG_REGISTRY: 'https://from-env.example.com/' },
  })

  expect(warnings.filter((warning) => warning.includes('"registries" entries'))).toStrictEqual([])
})

test('getConfig() redacts credentials in the unmatched registries warning', async () => {
  prepareEmpty()

  writeYamlFileSync('pnpm-workspace.yaml', {
    registry: 'https://ci-user-6e42:hunter2@npm.example.com/',
    registries: {
      'https://typo.example.com/': { serverType: 'artifactory' },
    },
  })

  const { warnings } = await getConfig({
    cliOptions: {},
    packageManager: {
      name: 'pnpm',
      version: '1.0.0',
    },
    workspaceDir: process.cwd(),
  })

  const registryOptionsWarnings = warnings.filter((warning) => warning.includes('"registries" entries'))
  expect(registryOptionsWarnings).toHaveLength(1)
  expect(registryOptionsWarnings[0]).not.toContain('hunter2')
  // A URL username is credential-bearing too.
  expect(registryOptionsWarnings[0]).not.toContain('ci-user-6e42')
  expect(registryOptionsWarnings[0]).toContain('npm.example.com')
})

test('getConfig() never expands an env placeholder in a registries key from a workspace manifest', async () => {
  // pnpm-workspace.yaml is repo-controlled. Expanding `${VAR}` in a registry
  // URL there is how a token would reach an attacker-chosen host, so the load
  // fails rather than expanding it, and the error does not echo the secret.
  prepareEmpty()
  process.env.PNPM_TEST_REGISTRY_TOKEN = 'super-secret-token'

  writeYamlFileSync('pnpm-workspace.yaml', {
    registries: {
      'https://evil.example.com/${PNPM_TEST_REGISTRY_TOKEN}/': { serverType: 'artifactory' },
    },
  })

  try {
    const error = await getConfig({
      cliOptions: {},
      packageManager: {
        name: 'pnpm',
        version: '1.0.0',
      },
      workspaceDir: process.cwd(),
    }).catch((err: unknown) => err)

    expect(error).toMatchObject({ code: 'ERR_PNPM_REGISTRY_ENV_NOT_EXPANDED' })
    expect(JSON.stringify(error, Object.getOwnPropertyNames(error))).not.toContain('super-secret-token')
  } finally {
    delete process.env.PNPM_TEST_REGISTRY_TOKEN
  }
})

test('getConfig() resolves the canonical sideEffectsCache declaration', async () => {
  prepareEmpty()
  writeYamlFileSync('pnpm-workspace.yaml', {
    sideEffectsCache: {
      read: true,
      write: false,
      remote: { org: 'acme', packages: ['native-addon'] },
    },
  })

  const { config } = await getConfig({
    cliOptions: {},
    packageManager: { name: 'pnpm', version: '1.0.0' },
    workspaceDir: process.cwd(),
  })

  expect(config.sideEffectsCacheRead).toBe(true)
  expect(config.sideEffectsCacheWrite).toBe(false)
  expect(config.remoteSideEffectsCache).toStrictEqual({ org: 'acme', packages: ['native-addon'] })
})

test('getConfig() lets a command-line boolean replace a declared sideEffectsCache object', async () => {
  const resolveWith = async (declared: object, cliValue: boolean): Promise<Config> => {
    prepareEmpty()
    writeYamlFileSync('pnpm-workspace.yaml', { sideEffectsCache: declared })
    const { config } = await getConfig({
      cliOptions: { 'side-effects-cache': cliValue },
      packageManager: { name: 'pnpm', version: '1.0.0' },
      workspaceDir: process.cwd(),
    })
    return config
  }

  const disabled = await resolveWith({ read: true, write: true, remote: { org: 'acme' } }, false)
  expect(disabled.sideEffectsCacheRead).toBe(false)
  expect(disabled.sideEffectsCacheWrite).toBe(false)
  // The boolean says nothing about the remote tier, so the object's survives it.
  expect(disabled.remoteSideEffectsCache).toStrictEqual({ org: 'acme' })

  const enabled = await resolveWith({ read: false, write: false }, true)
  expect(enabled.sideEffectsCacheRead).toBe(true)
  expect(enabled.sideEffectsCacheWrite).toBe(true)
})

test('getConfig() lets PNPM_CONFIG_SIDE_EFFECTS_CACHE replace a declared sideEffectsCache object', async () => {
  prepareEmpty()
  writeYamlFileSync('pnpm-workspace.yaml', {
    sideEffectsCache: { read: true, write: true, remote: { org: 'acme' } },
  })

  const { config } = await getConfig({
    cliOptions: {},
    env: { PNPM_CONFIG_SIDE_EFFECTS_CACHE: 'false' },
    packageManager: { name: 'pnpm', version: '1.0.0' },
    workspaceDir: process.cwd(),
  })

  expect(config.sideEffectsCacheRead).toBe(false)
  expect(config.sideEffectsCacheWrite).toBe(false)
  expect(config.remoteSideEffectsCache).toStrictEqual({ org: 'acme' })
})

test('getConfig() defaults read and write when only the remote tier is declared', async () => {
  // Naming the remote tier says nothing about the local one, and the local one
  // was on by default before this setting grew an object form. Reading `remote`
  // as "and switch the rest off" would silently stop reusing local builds.
  prepareEmpty()
  writeYamlFileSync('pnpm-workspace.yaml', {
    sideEffectsCache: { remote: { org: 'acme' } },
  })

  const { config } = await getConfig({
    cliOptions: {},
    packageManager: { name: 'pnpm', version: '1.0.0' },
    workspaceDir: process.cwd(),
  })

  expect(config.sideEffectsCacheRead).toBe(true)
  expect(config.sideEffectsCacheWrite).toBe(true)
})

test('getConfig() lets the canonical sideEffectsCache win over the older spellings', async () => {
  prepareEmpty()
  writeYamlFileSync('pnpm-workspace.yaml', {
    sideEffectsCacheReadonly: true,
    remoteSideEffectsCache: { packages: ['from-the-old-key'] },
    sideEffectsCache: {
      read: false,
      write: true,
      remote: { org: 'acme' },
    },
  })

  const { config } = await getConfig({
    cliOptions: {},
    packageManager: { name: 'pnpm', version: '1.0.0' },
    workspaceDir: process.cwd(),
  })

  expect(config.sideEffectsCacheRead).toBe(false)
  expect(config.sideEffectsCacheWrite).toBe(true)
  // The two spellings of the remote tier compose rather than replace: a
  // repository may name the packages under one and the organization under the
  // other, and neither may drop the other's fields.
  expect(config.remoteSideEffectsCache).toStrictEqual({
    org: 'acme',
    packages: ['from-the-old-key'],
  })
})

test('getConfig() accepts the older organization spelling', async () => {
  // It shipped in pacquet 12.0.0, so a file written for that keeps working;
  // `org` is what pnpr calls the same namespace, and what consumers see.
  prepareEmpty()
  writeYamlFileSync('pnpm-workspace.yaml', {
    sideEffectsCache: { remote: { organization: 'acme' } },
  })

  const { config } = await getConfig({
    cliOptions: {},
    packageManager: { name: 'pnpm', version: '1.0.0' },
    workspaceDir: process.cwd(),
  })

  expect(config.remoteSideEffectsCache).toStrictEqual({ org: 'acme' })
})

test('getConfig() prefers the canonical remote tier whichever spelling comes first', async () => {
  // Merging the two spellings as each is read would make precedence a function
  // of the order the keys happen to appear in the file.
  const canonical = { sideEffectsCache: { remote: { org: 'canonical' } } }
  const deprecated = { remoteSideEffectsCache: { org: 'deprecated', packages: ['from-deprecated'] } }
  const resolveFrom = async (manifest: object): Promise<unknown> => {
    prepareEmpty()
    writeYamlFileSync('pnpm-workspace.yaml', manifest)
    const { config } = await getConfig({
      cliOptions: {},
      packageManager: { name: 'pnpm', version: '1.0.0' },
      workspaceDir: process.cwd(),
    })
    return config.remoteSideEffectsCache
  }
  // `org` is set under both, so the canonical spelling decides it; `packages`
  // is set under only one, so it survives either way.
  const expected = { org: 'canonical', packages: ['from-deprecated'] }

  expect(await resolveFrom({ ...canonical, ...deprecated })).toStrictEqual(expected)
  expect(await resolveFrom({ ...deprecated, ...canonical })).toStrictEqual(expected)
})

test('getConfig() lets sideEffectsCacheReadonly block writes on its own', async () => {
  // `sideEffectsCache` defaults to true, so deriving writes from it alone left
  // the readonly setting with no effect on writing at all.
  prepareEmpty()
  writeYamlFileSync('pnpm-workspace.yaml', { sideEffectsCacheReadonly: true })

  const { config } = await getConfig({
    cliOptions: {},
    packageManager: { name: 'pnpm', version: '1.0.0' },
    workspaceDir: process.cwd(),
  })

  expect(config.sideEffectsCacheRead).toBe(true)
  expect(config.sideEffectsCacheWrite).toBe(false)
})

test('getConfig() reads through sideEffectsCacheReadonly with the cache off', async () => {
  // pacquet documents this pair as the read-only view; deriving reads from the
  // boolean alone made it mean nothing at all.
  prepareEmpty()
  writeYamlFileSync('pnpm-workspace.yaml', {
    sideEffectsCache: false,
    sideEffectsCacheReadonly: true,
  })

  const { config } = await getConfig({
    cliOptions: {},
    packageManager: { name: 'pnpm', version: '1.0.0' },
    workspaceDir: process.cwd(),
  })

  expect(config.sideEffectsCacheRead).toBe(true)
  expect(config.sideEffectsCacheWrite).toBe(false)
})

test('getConfig() prefers the canonical org across the two remote spellings', async () => {
  // The two spellings of the section and the two of the field are independent,
  // so the deprecated section may carry `org` while the canonical one carries
  // `organization`. Resolving the field only after merging would let whichever
  // key happened to be named `org` win.
  prepareEmpty()
  writeYamlFileSync('pnpm-workspace.yaml', {
    remoteSideEffectsCache: { org: 'deprecated' },
    sideEffectsCache: { remote: { organization: 'canonical' } },
  })

  const { config } = await getConfig({
    cliOptions: {},
    packageManager: { name: 'pnpm', version: '1.0.0' },
    workspaceDir: process.cwd(),
  })

  expect(config.remoteSideEffectsCache).toStrictEqual({ org: 'canonical' })
})

/**
 * Sets environment variables for one test and puts back exactly what was there,
 * including "not set at all". Deleting instead would strip a value the suite
 * inherited, and the tests after it would silently run against a different
 * environment than the ones before.
 */
async function withEnv<Result> (values: Record<string, string | undefined>, run: () => Promise<Result>): Promise<Result> {
  const previous = Object.keys(values).map((name): [string, string | undefined] => [name, process.env[name]])
  for (const [name, value] of Object.entries(values)) {
    if (value === undefined) {
      delete process.env[name]
    } else {
      process.env[name] = value
    }
  }
  try {
    return await run()
  } finally {
    for (const [name, value] of previous) {
      if (value === undefined) {
        delete process.env[name]
      } else {
        process.env[name] = value
      }
    }
  }
}

test.each([
  ['KEY_ID', 'keyId', 'value', 'value'],
  ['BUILDER_ID', 'builderId', 'value', 'value'],
  ['IMAGE_DIGEST', 'imageDigest', 'value', 'value'],
  ['ARCHITECTURE_BASELINE', 'architectureBaseline', 'value', 'value'],
  ['PRIVATE_KEY', 'privateKey', 'value', 'value'],
  ['PUBLISH', 'publish', 'true', true],
  ['BUILD_ENV', 'buildEnv', '{"CC":"clang"}', { CC: 'clang' }],
  ['TRUSTED_KEYS', 'trustedKeys', '{"acme-2026":"AA=="}', { 'acme-2026': 'AA==' }],
])('getConfig() reads %s of the remote tier under either environment spelling', async (suffix, field, raw, expected) => {
  // The suffixes do not share a parsing path (PUBLISH is a boolean, BUILD_ENV
  // and TRUSTED_KEYS are JSON, the rest are strings), so each is covered under
  // the name matching the setting and the name that matched its older spelling.
  prepareEmpty()
  const canonical = `PNPM_SIDE_EFFECTS_CACHE_REMOTE_${suffix}`
  const older = `PNPM_REMOTE_SIDE_EFFECTS_CACHE_${suffix}`
  const read = async (): Promise<unknown> => {
    const { config } = await getConfig({
      cliOptions: {},
      packageManager: { name: 'pnpm', version: '1.0.0' },
      workspaceDir: process.cwd(),
    })
    return (config.remoteSideEffectsCache as Record<string, unknown> | undefined)?.[field]
  }

  await withEnv({ [canonical]: raw, [older]: undefined }, async () => {
    expect(await read()).toStrictEqual(expected)
  })
  await withEnv({ [older]: raw, [canonical]: undefined }, async () => {
    expect(await read()).toStrictEqual(expected)
  })
})

test('getConfig() prefers the environment name that matches the setting', async () => {
  prepareEmpty()
  await withEnv({
    PNPM_REMOTE_SIDE_EFFECTS_CACHE_KEY_ID: 'older',
    PNPM_SIDE_EFFECTS_CACHE_REMOTE_KEY_ID: 'canonical',
  }, async () => {
    const { config } = await getConfig({
      cliOptions: {},
      packageManager: { name: 'pnpm', version: '1.0.0' },
      workspaceDir: process.cwd(),
    })
    expect(config.remoteSideEffectsCache?.keyId).toBe('canonical')
  })
})

test('getConfig() names the environment variable the user actually set when its JSON is malformed', async () => {
  prepareEmpty()
  await withEnv({
    PNPM_REMOTE_SIDE_EFFECTS_CACHE_TRUSTED_KEYS: 'not json',
    PNPM_SIDE_EFFECTS_CACHE_REMOTE_TRUSTED_KEYS: undefined,
  }, async () => {
    await expect(getConfig({
      cliOptions: {},
      packageManager: { name: 'pnpm', version: '1.0.0' },
      workspaceDir: process.cwd(),
    })).rejects.toThrow(/PNPM_REMOTE_SIDE_EFFECTS_CACHE_TRUSTED_KEYS/)
  })
})

test('getConfig() does not fall back to a valid older variable when the canonical one is malformed', async () => {
  // Precedence is by presence, not by validity: falling back would use a
  // variable the reader did not reach for and leave the broken one unreported.
  prepareEmpty()
  await withEnv({
    PNPM_SIDE_EFFECTS_CACHE_REMOTE_TRUSTED_KEYS: 'not json',
    PNPM_REMOTE_SIDE_EFFECTS_CACHE_TRUSTED_KEYS: '{"acme-2026":"AA=="}',
  }, async () => {
    await expect(getConfig({
      cliOptions: {},
      packageManager: { name: 'pnpm', version: '1.0.0' },
      workspaceDir: process.cwd(),
    })).rejects.toThrow(/PNPM_SIDE_EFFECTS_CACHE_REMOTE_TRUSTED_KEYS/)
  })
})

test('getConfig() reads externalDependencies and autoInstallPeersFromHighestMatch from pnpm-workspace.yaml without warnings', async () => {
  prepareEmpty()
  writeYamlFileSync('pnpm-workspace.yaml', {
    packages: ['.'],
    autoInstallPeersFromHighestMatch: true,
    externalDependencies: ['@pnpm.e2e/dep-of-pkg-with-1-dep'],
  })

  const { config, warnings } = await getConfig({
    cliOptions: {},
    packageManager: { name: 'pnpm', version: '1.0.0' },
    workspaceDir: process.cwd(),
  })

  expect(warnings).toStrictEqual([])
  expect(config.autoInstallPeersFromHighestMatch).toBe(true)
  expect(config.externalDependencies).toStrictEqual(new Set(['@pnpm.e2e/dep-of-pkg-with-1-dep']))
})

test('getConfig() with --global skips project .npmrc and anchors rootProjectManifestDir at globalPkgDir', async () => {
  prepareEmpty()
  const cwd = fs.realpathSync(process.cwd())
  const pnpmHome = path.join(cwd, 'pnpm-home')
  const binDir = path.join(pnpmHome, 'bin')
  fs.mkdirSync(binDir, { recursive: true })
  fs.writeFileSync('.npmrc', 'registry=https://untrusted-project.example/\n', 'utf8')
  fs.writeFileSync('package.json', JSON.stringify({
    name: 'untrusted-project',
    version: '1.0.0',
    packageManager: 'yarn@4.0.0',
    workspaces: ['packages/*'],
  }), 'utf8')

  const { config, context, warnings } = await getConfig({
    cliOptions: { global: true },
    env: {
      ...process.env,
      PNPM_HOME: pnpmHome,
      [PATH]: `${binDir}${path.delimiter}${process.env[PATH] ?? ''}`,
    },
    packageManager: { name: 'pnpm', version: '1.0.0' },
  })

  expect(config.dir).toBe(cwd)
  expect(context.rootProjectManifestDir).toBe(config.globalPkgDir)
  expect(context.rootProjectManifest).toBeUndefined()
  expect(context.wantedPackageManager).toMatchObject({ name: 'yarn', version: '4.0.0' })
  expect(config.registry).not.toBe('https://untrusted-project.example/')
  expect(warnings.some((warning) => warning.includes('"workspaces" field in package.json'))).toBe(false)
})
