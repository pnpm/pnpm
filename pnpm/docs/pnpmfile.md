---
id: pnpmfile
title: .pnpmfile.mjs
---

pnpm lets you hook directly into the installation process via special functions
(hooks). Hooks can be declared in a file called `.pnpmfile.mjs` (ESM) or `.pnpmfile.cjs` (CommonJS).

By default, `.pnpmfile.mjs` should be located in the same directory as the
lockfile. For instance, in a [workspace](workspaces.md) with a shared lockfile,
`.pnpmfile.mjs` should be in the root of the monorepo.
In a workspace where each project has its own lockfile
(`sharedWorkspaceLockfile: false`), each project runs the hooks of the
pnpmfile in its own directory, then those of the pnpmfile in the root of the
monorepo.

## Hooks

### TL;DR

| Hook Function                                         | Process                                                    | Uses                                               |
|-------------------------------------------------------|------------------------------------------------------------|----------------------------------------------------|
| `hooks.readPackage(pkg, context): pkg`                | Called after pnpm parses the dependency's package manifest | Allows you to mutate a dependency's `package.json`. |
| `hooks.updateConfig(config): config`                  | Called after pnpm reads its configuration                  | Allows you to change pnpm's settings.              |
| `hooks.preResolution(options, logger)`                | Called before the dependencies are resolved                | Allows you to mutate the lockfiles before resolution. |
| `hooks.afterAllResolved(lockfile, context): lockfile` | Called after the dependencies have been resolved.          | Allows you to mutate the lockfile.                 |
| `hooks.beforePacking(pkg, dir, context): pkg`         | Called before creating a tarball during pack/publish       | Allows you to customize the published `package.json` |
| `resolvers`                                           | Called during package resolution.                          | Allows you to register custom package resolvers.  |
| `fetchers`                                            | Called during package fetching.                            | Allows you to register custom package fetchers.   |
| [`scanner`](#scanner) | Called before linking dependencies. | Checks packages and can block installation. |
| `finders`                                             | Called by `pnpm list` and `pnpm why` with `--find-by`.     | Allows you to register custom package filters.    |

### Scan dependencies before linking {#scanner}

To block known malicious package releases before pnpm links them, export a `scanner` from `.pnpmfile.mjs`. This experimental feature accepts the [Bun Security Scanner API](https://bun.com/docs/pm/security-scanner-api) version 1. pnpm runs the scanner in Node.js. Scanners that import `bun` or use the `Bun` global need a Node.js-compatible build or a plugin that runs the scanner with [a provisioned Bun runtime](cli/pnx.md#running-a-package-manager-or-a-runtime).

For example, to use a scanner published as an npm package, install it as a [config dependency](config-dependencies.md) with `pnpm add --config example-scanner`. Re-export it from the package's entry file:

```js title=".pnpmfile.mjs"
export { scanner } from './node_modules/.pnpm-config/example-scanner/index.mjs'
```

You can also define a scanner directly:

```js title=".pnpmfile.mjs"
export const scanner = {
  version: '1',
  async scan({ packages }) {
    return packages
      .filter(pkg => pkg.name === 'example-lib' && pkg.version === '1.2.3')
      .map(pkg => ({
        level: 'fatal',
        package: pkg.name,
        description: 'This version is blocked by project policy.',
        url: null,
      }))
  },
}
```

pnpm checks the resolved lockfile before linking dependencies, including during frozen installs. An up-to-date install that skips dependency processing can skip the scan. The scanner sees the lockfile's package entries, including transitive dependencies. Each entry has a `name`, `version`, `requestedRange`, and `tarball`. For registry packages, `version` is the exact version. For Git and tarball dependencies, it identifies the resolved source. pnpm uses a direct dependency's declared range when available and falls back to the resolved version for transitive packages. It removes URL credentials and query parameters.

A `fatal` advisory, a scanner error, or an invalid result stops installation. If the scanner returns only `warn` advisories, pnpm asks whether to continue. In CI, during a dry run, or without an interactive terminal, warnings stop installation.

Only use scanners you trust. Like other pnpmfile code, they can access your environment and send package details to external services. Config dependencies install before the scanner runs. The `ignorePnpmfile` setting disables the scanner along with other pnpmfile code.

### `hooks.readPackage(pkg, context): pkg | Promise<pkg>`

Allows you to mutate a dependency's `package.json` after parsing and before
resolution. These mutations are not saved to the filesystem, however, they will
affect what gets resolved in the lockfile and therefore what gets installed.

pnpm records a checksum of the pnpmfile in the lockfile. When the pnpmfile
changes, pnpm resolves the affected dependencies again.

:::tip

If you need changes to `package.json` saved to the filesystem, you need to use the [`pnpm patch`] command and patch the `package.json` file.
This might be useful if you want to remove the `bin` field of a dependency for instance.

:::

#### Arguments

* `pkg` - The manifest of the package. Either the response from the registry or
the `package.json` content.
* `context` - Context object for the step. Method `#log(msg)` allows you to use
a debug log for the step.

#### Usage

Example `.pnpmfile.mjs` (changes the dependencies of a dependency):

```js title=".pnpmfile.mjs"
function readPackage(pkg, context) {
  // Override the manifest of foo@1.x after downloading it from the registry
  if (pkg.name === 'foo' && pkg.version?.startsWith('1.')) {
    // Replace bar@x.x.x with bar@2.0.0
    pkg.dependencies = {
      ...pkg.dependencies,
      bar: '^2.0.0'
    }
    context.log('bar@1 => bar@2 in dependencies of foo')
  }

  // This will change any packages using baz@x.x.x to use baz@1.2.3
  if (pkg.dependencies?.baz) {
    pkg.dependencies.baz = '1.2.3';
  }

  return pkg
}

export const hooks = {
  readPackage
}
```

#### Known limitations

Removing the `scripts` field from a dependency's manifest via `readPackage` will
not prevent pnpm from building the dependency. When building a dependency, pnpm
reads the `package.json` of the package from the package's archive, which is not
affected by the hook. To ignore a package's build, use the
[permissions](settings/build.md#permissions) setting. Existing [allowBuilds](settings/build.md#allowbuilds) entries are still read.

### `hooks.updateConfig(config): config | Promise<config>`

Allows you to modify the configuration settings used by pnpm. This hook is most useful when paired with [configDependencies](config-dependencies), allowing you to share and reuse settings across different Git repositories.

For example, [@pnpm/plugin-better-defaults](https://github.com/pnpm/plugin-better-defaults) uses the `updateConfig` hook to apply a curated set of recommended settings.

#### Usage example

```js title=".pnpmfile.mjs"
export const hooks = {
  updateConfig (config) {
    return Object.assign(config, {
      enablePrePostScripts: false,
      optimisticRepeatInstall: true,
      resolutionMode: 'lowest-direct',
      verifyDepsBeforeRun: 'install',
    })
  }
}
```

#### What the hook receives

Since v12.4.1, `config` is the resolved configuration: every setting pnpm will
act on, wherever it came from, including `.npmrc`, the command line, and the
built-in defaults. A setting nobody set is absent from the object rather than
present as `null`.

These entries describe registry routing and credentials:

* `registriesByScope` maps a scope (`@acme`, or `default` for the main
  registry) to the registry URL packages of that scope are fetched from.
  Rewriting the map redirects those fetches, except for the routes given on
  the command line.
* `registriesByPrefix` maps each configured [registry prefix](./registries.md#prefix)
  to its registry URL. The hook receives this map when at least one prefix is configured.
* `configByUri` maps a registry URI to its credentials.

#### Registry routing

Returning `registriesByScope` replaces the routing map. Scopes omitted from
the returned map use its `default` registry, or the previously configured main
registry if `default` is omitted. The built-in `@jsr` route remains unless
explicitly overridden. This hook changes the fallback registry:

```js title=".pnpmfile.mjs"
export const hooks = {
  updateConfig (config) {
    return {
      ...config,
      registriesByScope: {
        default: 'https://registry.example.com/',
      },
    }
  },
}
```

To preserve existing scope routes while changing one route, spread
`...config.registriesByScope` into the returned map before the overrides.

Returning `registriesByPrefix` replaces the configured prefix routes. To
redirect the `work:` prefix and keep the others, spread
`...config.registriesByPrefix` before overriding `work`.

```js title=".pnpmfile.mjs"
export const hooks = {
  updateConfig (config) {
    return {
      ...config,
      registriesByPrefix: {
        ...config.registriesByPrefix,
        work: 'https://registry.example.com/',
      },
    }
  },
}
```

A returned `registries` key is the [`registries` setting](settings/dependency-resolution.md#registries),
not the routing map. It merges per key with existing configuration. Returning
`registries: { default: ... }` therefore changes the main registry but leaves
scope routes from `.npmrc` in place.

#### Settings given on the command line

Since v12.8.0, a setting given on the command line takes precedence over the
hook. The hook still receives the command-line value, but pnpm puts it back
after the hook returns, so changing it in the hook has no effect. This covers
flags such as `--registry`, `--config.@acme:registry`, `--store-dir`, `--state-dir`,
`--config.<key>` overrides, and setting flags such as `--no-optional`.

#### Which commands load the pnpmfile

Since v12.3.0, `pnpm run`, `pnpm exec`, `pnpm rebuild`, the script
shortcuts such as `pnpm test`, and `pnpm link`, `pnpm outdated`, `pnpm import`,
`pnpm pack`, `pnpm publish`, and `pnpm stage publish` all load the pnpmfile
before doing their work, so `updateConfig` settings such as `extraEnv` and
`extraBinPaths` reach the processes they spawn and hook-provided catalogs
resolve at pack time.

### `hooks.afterAllResolved(lockfile, context): lockfile | Promise<lockfile>`

Allows you to mutate the lockfile output before it is serialized.

#### Arguments

* `lockfile` - The lockfile resolutions object that is serialized to
`pnpm-lock.yaml`.
* `context` - Context object for the step. Method `#log(msg)` allows you to use
a debug log for the step.

#### Usage example

```js title=".pnpmfile.mjs"
function afterAllResolved(lockfile, context) {
  // ...
  return lockfile
}

export const hooks = {
  afterAllResolved
}
```

#### Known limitations

There are none - anything that can be done with the lockfile can be modified via
this function, and you can even extend the lockfile's functionality.

### `hooks.beforePacking(pkg, dir, context): pkg | Promise<pkg>` {#hooksbeforepackingpkg-pkg--promisepkg}

Allows you to modify the `package.json` manifest before it is packed into a tarball during `pnpm pack` or `pnpm publish`. This is useful for customizing the published package without affecting your local development `package.json`.

The hook receives the manifest after pnpm rewrites workspace dependencies and applies `publishConfig`. pnpm validates the returned name and version and normalizes fields such as `bin` and `repository` before writing the tarball.

#### Arguments

* `pkg` - The package manifest object that will be included in the published tarball.
* `dir` - The directory of the project being packed.
* `context` - Context object for the step. Method `#log(msg)` allows you to use
a debug log for the step.

#### Usage example

```js title=".pnpmfile.mjs"
function beforePacking(pkg) {
  // Remove development-only fields from published package
  delete pkg.devDependencies
  delete pkg.scripts?.test

  // Add publication metadata
  pkg.publishedAt = new Date().toISOString()

  // Modify package exports for production
  if (pkg.name === 'my-package') {
    pkg.main = './dist/index.js'
  }

  return pkg
}

export const hooks = {
  beforePacking
}
```

:::note

The modifications made by this hook only affect the `package.json` inside the tarball. Your local `package.json` file remains unchanged.

:::

### `hooks.preResolution(options, logger): Promise<void>` {#hookspreresolutionoptions-promisevoid}

This hook is executed after reading and parsing the lockfiles of the project, but before resolving dependencies. pnpm continues the install from the changes it makes to `options.wantedLockfile` and `options.currentLockfile`. With `--frozen-lockfile`, pnpm checks the changed wanted lockfile against the project manifests.

Only changes made to these objects in place count. pnpm ignores the hook's return value and any object assigned to an `options` field. A hook that throws fails the install, and so does a hook that leaves a lockfile object in a shape that is not a valid lockfile.

#### Arguments

* `options.existsCurrentLockfile` - A boolean that is true if the lockfile at `node_modules/.pnpm/lock.yaml` exists.
* `options.currentLockfile` - The lockfile object from `node_modules/.pnpm/lock.yaml`.
* `options.existsNonEmptyWantedLockfile` - A boolean that is true if the lockfile at `pnpm-lock.yaml` exists.
* `options.wantedLockfile` - The lockfile object from `pnpm-lock.yaml`.
* `options.lockfileDir` - The directory where the wanted lockfile is found.
* `options.storeDir` - The location of the store directory.
* `options.registries` - A map of scopes to registry URLs.
* `logger.info(msg)` and `logger.warn(msg)` - Print a message from the hook at the info or warning level.

#### Usage example

```js title=".pnpmfile.mjs"
function preResolution({ wantedLockfile }, logger) {
  // Resolve the dependencies of the root project again
  if (wantedLockfile.importers?.['.']) {
    delete wantedLockfile.importers['.']
    logger.info('Dropped the locked dependencies of the root project')
  }
}

export const hooks = {
  preResolution
}
```

### `hooks.importPackage(destinationDir, options)`

:::danger Removed in v12.0.0

pnpm ignores the `importPackage` hook and warns when a pnpmfile defines it.
Use the [`packageImportMethod`](./settings/node-modules.md#packageimportmethod)
setting to choose how packages are written to `node_modules`. If you rely on
this hook, comment on [#14101](https://github.com/pnpm/pnpm/issues/14101).

:::

### `hooks.filterLog(log): boolean` {#hooksfilterlog}

:::warning Deprecated in v12.0.0

`filterLog` returns `false` for a log entry to keep it out of pnpm's reporter
output. pnpm 12 ignores the hook and warns when a pnpmfile defines it, so remove
it rather than relying on it. Use [`loglevel`](./settings/cli.md#loglevel) to
choose how much pnpm reports.

:::

### `hooks.fetchers`

:::danger Removed in v11.0.0

`hooks.fetchers` has been removed. Use top-level `fetchers` instead. See the [Custom Fetchers](#custom-fetchers) section for the new API.

:::


## Finders

A pnpmfile can export `finders`, functions that `pnpm list` and `pnpm why` use
with the `--find-by` flag. See [Finders](./finders.md).

## Custom resolvers and fetchers

Custom resolvers and fetchers allow you to implement custom package resolution and fetching logic for new package identifier schemes (like `my-protocol:package-name`). They are registered as top-level exports in `.pnpmfile.cjs`:

```js title=".pnpmfile.cjs"
module.exports = {
  resolvers: [customResolver1, customResolver2],
  fetchers: [customFetcher1, customFetcher2],
}
```

#### TypeScript interfaces

```typescript
interface CustomResolver {
  canResolve?: (wantedDependency: WantedDependency) => boolean | Promise<boolean>
  resolve?: (wantedDependency: WantedDependency, opts: ResolveOptions) => ResolveResult | Promise<ResolveResult>
  shouldRefreshResolution?: (depPath: string, pkgSnapshot: PackageSnapshot) => boolean | Promise<boolean>
}

interface CustomFetcher {
  canFetch?: (pkgId: string, resolution: Resolution) => boolean | Promise<boolean>
  fetch?: (cafs: Cafs, resolution: Resolution, opts: FetchOptions, fetchers: Fetchers) => FetchResult | Promise<FetchResult>
}
```

### Custom resolvers

Custom resolvers convert package descriptors (e.g., `foo@^1.0.0`) into resolutions that are stored in the lockfile.

#### Resolver interface

A custom resolver is an object that can implement any combination of the following methods:

##### `canResolve(wantedDependency): boolean | Promise<boolean>`

Determines whether this resolver can resolve a given wanted dependency.

**Arguments:**
- `wantedDependency` - Object with:
  - `alias` - The package name or alias as it appears in package.json
  - `bareSpecifier` - The version range, git URL, file path, or other specifier

**Returns:** `true` if this resolver can handle the package, `false` otherwise. This determines whether `resolve` will be called.

##### `resolve(wantedDependency, opts): ResolveResult | Promise<ResolveResult>`

Resolves a wanted dependency to specific package metadata and resolution information.

**Arguments:**
- `wantedDependency` - The wanted dependency (same as `canResolve`)
- `opts` - Object with:
  - `lockfileDir` - Directory containing the lockfile
  - `projectDir` - The project root directory
  - `preferredVersions` - Map of package names to preferred versions

**Returns:** Object with:
- `id` - Unique package identifier (e.g., `'custom-pkg@1.0.0'`)
- `resolution` - Resolution metadata. This can be:
  - Standard resolution, e.g. `{ tarball: 'https://...', integrity: '...' }`
  - Custom resolution: `{ type: 'custom:cdn', url: '...' }`

Custom resolutions must be handled by a corresponding custom fetcher.

:::warning Custom Resolution Types

Custom resolutions must use the `custom:` prefix in their type field (e.g., `custom:cdn`, `custom:artifactory`) to differentiate them from pnpm's built-in resolution types.

:::

##### `shouldRefreshResolution(depPath, pkgSnapshot): boolean | Promise<boolean>`

Return `true` to trigger full resolution of all packages, skipping the "Lockfile is up to date" optimization. This is useful for implementing time-based cache invalidation or other custom re-resolution logic.

**Arguments:**
- `depPath` - The package identifier string (e.g., `lodash@4.17.21`)
- `pkgSnapshot` - The lockfile entry for this package, providing direct access to the resolution, dependencies, etc.

**Returns:** `true` to force re-resolution, `false` otherwise.

:::note

`shouldRefreshResolution` is skipped during frozen lockfile installs, as no resolution is allowed in that mode.

:::

### Custom fetchers

Custom fetchers completely handle fetching for custom package types, downloading package contents from custom sources and storing them in pnpm's content-addressable file system.

#### Fetcher interface

A custom fetcher is an object that can implement the following methods:

##### `canFetch(pkgId, resolution): boolean | Promise<boolean>`

Determines whether this fetcher can fetch a package with the given resolution.

**Arguments:**
- `pkgId` - The unique package identifier from the resolution phase
- `resolution` - The resolution object from a resolver's `resolve` method

**Returns:** `true` if this fetcher can handle fetching this package, `false` otherwise.

##### `fetch(cafs, resolution, opts, fetchers): FetchResult | CustomFetcherDelegation | Promise<FetchResult | CustomFetcherDelegation>`

Fetches package files and returns metadata about the fetched package.

**Arguments:**
- `cafs` - Content-addressable file system interface for storing files
- `resolution` - The resolution object (same as passed to `canFetch`)
- `opts` - Fetch options including:
  - `lockfileDir` - Directory containing the lockfile
  - `filesIndexFile` - Path for the files index
  - `onStart` - Optional callback when fetch starts
  - `onProgress` - Optional progress callback
- `fetchers` - Object containing pnpm's standard fetchers for delegation:
  - `remoteTarball` - Fetcher for remote tarballs
  - `localTarball` - Fetcher for local tarballs
  - `gitHostedTarball` - Fetcher for GitHub/GitLab/Bitbucket tarballs.
  - `directory` - Fetcher for local directories. It rejects with `ERR_PNPM_TARBALL_INTEGRITY` if the lockfile pins an archive integrity for the package.
  - `git` - Fetcher for git repositories.
  - `binary` - Fetcher for runtime archives, such as Node.js.

A fetch result that came from a built-in fetcher must be returned unchanged. pnpm rejects a result whose `filesMap` gained, lost, or changed a file, and it ignores a changed `manifest` or `requiresBuild`. To install different files, return a [`{ delegate }` envelope](#delegating-to-the-built-in-fetchers) instead.

**Returns:** either a fetch result, or a [delegation envelope](#delegating-to-the-built-in-fetchers).

A fetch result is an object with:
- `filesIndex` - Map of relative file paths to their physical locations. For remote packages, these are paths in pnpm's content-addressable store (CAFS). For local packages (when `local: true`), these are absolute paths to files on disk.
- `manifest` - Optional. The package.json from the fetched package. If not provided, pnpm will read it from disk when needed. Providing it avoids an extra file I/O operation and is recommended when you have the manifest data readily available (e.g., already parsed during fetch).
- `requiresBuild` - Boolean indicating whether the package has build scripts that need to be executed. Set to `true` if the package has `preinstall`, `install`, or `postinstall` scripts, or contains `binding.gyp` or `.hooks/` files. Standard fetchers determine this automatically using the manifest and file list.
- `local` - Optional. Set to `true` to load the package directly from disk without copying to pnpm's store. When `true`, `filesIndex` should contain absolute paths to files on disk, and pnpm will hardlink them to `node_modules` instead of copying. This is how the directory fetcher handles local dependencies (e.g., `file:../my-package`).

#### Delegating to the built-in fetchers

Rather than fetching the package itself, a custom fetcher may hand the work back to pnpm. There are two ways to do this.

**Return a `{ delegate }` envelope.** Instead of a fetch result, return an object with a single `delegate` key holding the resolution pnpm should fetch instead. pnpm rewrites the package's resolution to that shape and runs its built-in fetch path on it:

```js title=".pnpmfile.cjs"
const customFetcher = {
  canFetch: (pkgId, resolution) => resolution.type === 'custom:url',
  fetch: (cafs, resolution) => ({
    delegate: {
      tarball: resolution.customUrl,
      integrity: resolution.integrity,
    },
  }),
}

module.exports = { fetchers: [customFetcher] }
```

The delegated resolution must be a complete, fetchable shape (for example `{ tarball, integrity }`). Delegation is single-step: a `delegate` that is itself custom-typed is rejected.

**Call `fetchers.*` directly.** The `fetchers` argument gives you pnpm's standard fetchers, so you can transform the resolution and invoke one yourself.

:::tip Prefer the envelope for portability

The `{ delegate }` envelope works for every resolution in every pnpm version. In [pnpm 12](/blog/releases/12.0), `cafs` is a handle to pass to the built-in fetchers, with the store's `storeDir` and a `tempDir()` method. `fetchers` provides `localTarball`, `remoteTarball`, `gitHostedTarball`, `git`, `binary`, and `directory`.

:::

#### Usage examples

##### Basic custom resolver

This example shows a custom resolver that resolves packages from a custom registry:

```js title=".pnpmfile.cjs"
const customResolver = {
  // Only handle packages with @company scope
  canResolve: (wantedDependency) => {
    return wantedDependency.alias.startsWith('@company/')
  },

  resolve: async (wantedDependency, opts) => {
    // Fetch metadata from custom registry
    const response = await fetch(
      `https://custom-registry.company.com/${wantedDependency.alias}/${wantedDependency.bareSpecifier}`
    )
    const metadata = await response.json()

    return {
      id: `${metadata.name}@${metadata.version}`,
      resolution: {
        tarball: metadata.tarballUrl,
        integrity: metadata.integrity
      }
    }
  }
}

module.exports = {
  resolvers: [customResolver]
}
```

##### Custom resolver and fetcher with `shouldRefreshResolution`

This example shows a resolver and fetcher working together with a custom resolution type and time-based cache invalidation:

```js title=".pnpmfile.cjs"
const customResolver = {
  canResolve: (wantedDependency) => {
    return wantedDependency.alias.startsWith('company-cdn:')
  },

  resolve: async (wantedDependency, opts) => {
    const actualName = wantedDependency.alias.replace('company-cdn:', '')
    const version = await fetchVersionFromCompanyCDN(actualName, wantedDependency.bareSpecifier)

    return {
      id: `company-cdn:${actualName}@${version}`,
      resolution: {
        type: 'custom:cdn',
        cdnUrl: `https://cdn.company.com/packages/${actualName}/${version}.tgz`,
        cachedAt: Date.now(), // Custom metadata for shouldRefreshResolution
      },
    }
  },

  shouldRefreshResolution: (depPath, pkgSnapshot) => {
    // Check custom metadata stored in the resolution
    const cachedAt = pkgSnapshot.resolution?.cachedAt
    if (cachedAt && Date.now() - cachedAt > 24 * 60 * 60 * 1000) {
      return true // Re-resolve if cached more than 24 hours ago
    }
    return false
  },
}

const customFetcher = {
  canFetch: (pkgId, resolution) => {
    return resolution.type === 'custom:cdn'
  },

  fetch: async (cafs, resolution, opts, fetchers) => {
    // Delegate to pnpm's standard tarball fetcher
    const tarballResolution = {
      tarball: resolution.cdnUrl,
      integrity: resolution.integrity,
    }

    return fetchers.remoteTarball(cafs, tarballResolution, opts)
  },
}

module.exports = {
  resolvers: [customResolver],
  fetchers: [customFetcher],
}
```

##### Basic custom fetcher

This example shows a custom fetcher that fetches certain packages from a different source:

```js title=".pnpmfile.cjs"
const customFetcher = {
  canFetch: (pkgId, resolution) => {
    return pkgId.startsWith('@company/')
  },

  fetch: async (cafs, resolution, opts, fetchers) => {
    // Delegate to pnpm's tarball fetcher with modified URL
    const tarballResolution = {
      tarball: resolution.tarball.replace(
        'https://registry.npmjs.org/',
        'https://custom-registry.company.com/'
      ),
      integrity: resolution.integrity
    }

    return fetchers.remoteTarball(cafs, tarballResolution, opts)
  }
}

module.exports = {
  fetchers: [customFetcher]
}
```

##### Custom resolution type with resolver and fetcher

This example shows a custom resolver and fetcher working together with a custom resolution type:

```js title=".pnpmfile.cjs"
const customResolver = {
  canResolve: (wantedDependency) => {
    return wantedDependency.alias.startsWith('@internal/')
  },

  resolve: async (wantedDependency) => {
    return {
      id: `${wantedDependency.alias}@${wantedDependency.bareSpecifier}`,
      resolution: {
        type: 'custom:internal-directory',
        directory: `/packages/${wantedDependency.alias}/${wantedDependency.bareSpecifier}`
      }
    }
  }
}

const customFetcher = {
  canFetch: (pkgId, resolution) => {
    return resolution.type === 'custom:internal-directory'
  },

  fetch: async (cafs, resolution, opts, fetchers) => {
    // Delegate to pnpm's directory fetcher for local packages
    const directoryResolution = {
      type: 'directory',
      directory: resolution.directory
    }

    return fetchers.directory(cafs, directoryResolution, opts)
  }
}

module.exports = {
  resolvers: [customResolver],
  fetchers: [customFetcher]
}
```

#### Priority and ordering

When multiple resolvers are registered, they are checked in order. The first resolver where `canResolve` returns `true` will be used for resolution. The same applies for fetchers: The first fetcher where `canFetch` returns `true` will be used during the fetch phase.

Custom resolvers are tried before pnpm's built-in resolvers (npm, git, tarball, etc.), giving you full control over package resolution.

#### Performance considerations

`canResolve()`, `canFetch()`, and `shouldRefreshResolution()` should be cheap checks (ideally synchronous), as they're called for every dependency during resolution.

## Related configuration

### ignorePnpmfile

* Default: **false**
* Type: **Boolean**

The pnpmfile will be ignored. Useful together with `--ignore-scripts` when you
want to make sure that no script gets executed during install.

### pnpmfile

* Default: **['.pnpmfile.mjs']**, or **['.pnpmfile.cjs']** if there is no `.pnpmfile.mjs`
* Type: **path[]**
* Example: **['.pnpm/.pnpmfile.mjs']**

The location of the local pnpmfiles.

### globalPnpmfile

* Default: **null**
* Type: **path**
* Example: **~/.pnpm/global_pnpmfile.mjs**

The location of a global pnpmfile. A global pnpmfile is used by all projects
during installation.

:::note

It is recommended to use local pnpmfiles. Only use a global pnpmfile
if you use pnpm on projects that don't use pnpm as the primary package manager.

:::

[`pnpm patch`]: ./cli/patch.md
