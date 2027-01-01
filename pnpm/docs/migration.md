---
id: migration
title: Migrating from pnpm 12
---

pnpm 13 reads the same `pnpm-lock.yaml`, `pnpm-workspace.yaml`, and store as pnpm 12. This page lists the steps and the behavior changes that can need action.

## Steps

1. If the project uses pnpm 11 or older, upgrade it to pnpm 12 first. Follow [Migrating from v10](https://pnpm.io/12.x/migration) and [Migrating from pnpm 11](https://pnpm.io/12.x/migration-v11) in the pnpm 12 docs.
2. Read the [behavior changes](#behavior-changes) below and act on those that apply to your project before you install with pnpm 13. For example, list a git hook installer in `sideEffectsCache.exclude` first.
3. Update pnpm. In a project that pins pnpm through `packageManager` or `devEngines.packageManager`, run this in the workspace root to update the pin as well:

   ```sh
   pnpm self-update 13
   ```

   If you install pnpm 13 another way, or [`pmOnFail`](./settings/cli.md#pmonfail) is `ignore` in any of your settings, also update the pin by hand. Otherwise other environments keep running the pinned pnpm 12.
4. Run `pnpm install`.
5. Commit the updated `package.json`, `pnpm-lock.yaml`, and every settings file you changed.

## Behavior changes

### Command-line options

- For settings without a flag, use `--config.<key>=<value>`. For example, replace
  `--local-address=127.0.0.1` with `--config.local-address=127.0.0.1`.
  Check the spelling of each key. pnpm now rejects unknown settings.
- Pass setting values with `=`. For example, change `--ignore-scripts false` to
  `--config.ignore-scripts=false` and `--link-workspace-packages deep` to
  `--link-workspace-packages=deep`.
- Use only documented negative flags. For example, replace `--provenance=false`
  with `--no-provenance`. On `install` and `add`, `--prod=false` and `--dev=false` still work.
- Use `pnpm help` to list all commands. Remove `--all` and `-a` from help calls.
- Use one spelling of an option per command. Remove `--prefix` when you pass
  `--dir` and `--store` when you pass `--store-dir`.

### `_auth` tokens no longer route packages

Tokens under [`_auth`](./npmrc.md#_auth) in the global `config.yaml` now only authenticate. A `"@"` token no longer makes its registry the default, and an `"@org"` token no longer routes `@org/*` packages. Declare those routes under [`registries`](./registries.md) in the same file. The `pnpm_config__auth` environment variable still routes packages.

### Auth settings must name their registry

pnpm fails with `ERR_PNPM_UNSCOPED_AUTH` when a `.npmrc`, `auth.ini`, or the command line sets `_authToken`, `_auth`, `username`, `_password`, `tokenHelper`, `cert`, or `key` without a registry URL in the key. pnpm 12 sent such a setting to the registry declared in the same file, or to npmjs. Prefix each key with that registry, as the error shows:

```ini
//registry.npmjs.org/:_authToken=<token>
```

### Releases less than a day old need approval by default

When you left the minimum release age unset, pnpm 12 could install a younger release and save an exclusion automatically. With the default [`agePolicy`](./settings/dependency-resolution.md#agepolicy), pnpm 13 asks for approval when every matching version is less than a day old and prompting is available. If pnpm cannot prompt, resolution fails without adding an exclusion. This includes CI, `pnpm install --dry-run`, `crate:` dependencies, and resolution through a pnpr server.

You can wait for a release to reach the minimum age or add it to [`agePolicy.exclude`](./settings/dependency-resolution.md#agepolicy) and commit the exclusion. Existing exclusions still apply. Missing publication times still produce a warning by default.

If [`verifyDepsBeforeRun`](./settings/build.md#verifydepsbeforerun) reports that `minimumReleaseAgeStrict` changed after the upgrade, run `pnpm install` once to record the new policy.

To keep the pnpm 12 defaults, set `agePolicy: {onFail: warn}` in `pnpm-workspace.yaml`. To allow younger releases without changing your policy for missing publication times, set only `noMatureVersion`.

```yaml title="pnpm-workspace.yaml"
agePolicy:
  onFail:
    noMatureVersion: warn
```

### The flat hoisting settings are deprecated

pnpm warns about `hoist`, `hoistPattern`, `publicHoistPattern`, `shamefullyHoist`, and `hoistingLimits` in `pnpm-workspace.yaml`. They still apply. pnpm 12.23.0 and newer accept the [`nodeLinker`](./settings/node-modules.md#nodelinker) object.

Keep your current linker. Remove settings that none of your linkers use.

- With `hoisted`, move only `hoistingLimits` into the `nodeLinker` object.
- With `isolated`, move `hoistPattern` to `hoist.private` and `publicHoistPattern` to `hoist.public`. For `shamefullyHoist: false`, set `public: []`.
- With `pnp` or `loaded`, remove all five settings.

For example, a project with `shamefullyHoist: true` and `hoist: false` can keep its layout with this configuration.

```yaml title="pnpm-workspace.yaml"
nodeLinker:
  type: isolated
  hoist:
    public: ['*'] # shamefullyHoist: true
    private: [] # hoist: false
```

Replace a `null` `hoistPattern` or `publicHoistPattern` with `[]`. In the object, `null` keeps the pattern from lower-priority sources.

### A relative `storeDir` in the global `config.yaml` fails

pnpm fails with `ERR_PNPM_RELATIVE_STORE_DIR` when [`storeDir`](./settings/store.md#storedir) in the global `config.yaml` is a relative path. Use an absolute path or one that starts with `~/`.

### Native addons must supply `node-gyp`

pnpm no longer bundles `node-gyp`. If an addon fails to install because `node-gyp` is missing, add it to the addon's dependencies. For a third-party addon, declare it through [`packageExtensions`](./settings/dependency-resolution.md#packageextensions).

### pnpm caches builds that change no package files

pnpm caches a dependency build that changes no files in its package. Other installs on the machine reuse the package without running its scripts. A build whose effect lands outside its package, such as a git hook installer, now runs only in the first project on the machine that installs it. List such packages in [`sideEffectsCache.exclude`](./settings/build.md#sideeffectscacheexclude).

### Peers come only from the project

A project gets a peer dependency only from its own dependencies, or from the workspace root's dependencies with [`resolvePeersFromWorkspaceRoot`](./settings/peer-dependencies.md#resolvepeersfromworkspaceroot). Another workspace project no longer supplies one. pnpm 13 no longer has the `projectScopedOptionalPeers` setting. Delete it from `pnpm-workspace.yaml`.

With [`autoInstallPeers: false`](./settings/peer-dependencies.md#autoinstallpeers), a required peer that another project supplied in pnpm 12 is now reported as missing. Add it to the project's dependencies, or to the workspace root's. With the default `autoInstallPeers: true`, pnpm installs it for the project, unless the project's dependencies require conflicting versions of it. Resolve such a conflict as described in [Version conflicts](./settings/peer-dependencies.md#version-conflicts).

Projects that install the same package no longer share the instance that has the most optional peers resolved, as they did with `dedupePeerDependents`. Each project gets the instance that has the optional peers its own dependencies provide, so a workspace can hold several instances of one package. A type from one instance is not assignable to the same type from another when its class has private members. This can break type checking of a workspace package that exports helpers typed with such a package. To give every project the same instance, add its optional peers to the workspace root's dependencies and keep `resolvePeersFromWorkspaceRoot` on. A project that depends on another version of such a peer keeps its own instance, so use one version of each peer across the workspace.

A lockfile from pnpm 12 keeps peers that another project supplied until pnpm resolves it again. Run `pnpm dedupe` to apply the new rule right away.

### The `filterLog` hook is removed

Remove [`hooks.filterLog`](./pnpmfile.md#hooksfilterlog) from your pnpmfile. pnpm 12 ignored the hook and printed a warning. pnpm 13 fails with `ERR_PNPM_FILTER_LOG_REMOVED` and lists the files that define it. Use [`loglevel`](./settings/cli.md#loglevel) to control how much pnpm reports.

### `pnpm env` is removed

`pnpm env` fails with `ERR_PNPM_ENV_REMOVED`. Use these commands instead:

| pnpm 12 | pnpm 13 |
| --- | --- |
| `pnpm env use --global <version>` | [`pnpm runtime set node <version> -g`](./cli/runtime.md#set) |
| `pnpm env remove --global <version>` | [`pnpm runtime unset node -g`](./cli/runtime.md#unset) |
| `pnpm env list` | [`pnpm view node versions`](./cli/view.md#nodejs) |

`pnpm runtime unset node -g` takes no version. It removes the global Node.js and every Node.js version that older pnpm versions installed.

### `overrides` values no longer reference dependencies with `$`

An `overrides` value such as `"$foo"`, which copied the specifier the root `package.json` declares for `foo`, fails with `ERR_PNPM_OVERRIDE_VERSION_REFERENCE`. pnpm 12 warned about it. Define the version in a [catalog](./catalogs.md), and reference it with `catalog:` from both the dependency and the override:

```yaml title="pnpm-workspace.yaml"
catalog:
  foo: ^1.0.0
overrides:
  foo: "catalog:"
```

```json title="package.json"
{
  "dependencies": {
    "foo": "catalog:"
  }
}
```

### pnpm 10 build settings are unrecognized

pnpm 12 ignored `onlyBuiltDependencies`, `onlyBuiltDependenciesFile`, `neverBuiltDependencies`, and `ignoredBuiltDependencies` without a warning. pnpm 13 reports them as unrecognized settings and names [`allowBuilds`](./settings/build.md#allowbuilds) as their replacement. If the running pnpm satisfies the project's pin, `pnpm install` fails with `ERR_PNPM_UNRECOGNIZED_WORKSPACE_SETTINGS`. Move each package into `allowBuilds`, as shown in [Migrating from older settings](./settings/build.md#allowbuilds), and delete the old settings.

### `useBetaCli`, `enablePnp`, `npmPath`, and `unsafePerm` are no longer recognized

pnpm 13 reports these settings as unrecognized. If the running pnpm satisfies the project's pin, `pnpm install` fails with `ERR_PNPM_UNRECOGNIZED_WORKSPACE_SETTINGS`. Delete them from `pnpm-workspace.yaml`.

`useBetaCli`, `enablePnp`, and `npmPath` had no effect in pnpm 12. `unsafePerm` only decided the `TMPDIR` of lifecycle scripts. When `unsafePerm` was `false`, pnpm 12 set `TMPDIR` to the package's `node_modules/.tmp` directory for most lifecycle scripts. `false` was the default when pnpm ran as root. pnpm 13 does not set `TMPDIR` for any script, as npm does not. The `--unsafe-perm` and `--no-unsafe-perm` flags are still accepted, and have no effect.

### `scriptsPrependNodePath` is no longer recognized

pnpm 12 ignored the `scriptsPrependNodePath` setting. pnpm 13 reports it as an unrecognized setting. If the running pnpm satisfies the project's pin, `pnpm install` fails with `ERR_PNPM_UNRECOGNIZED_WORKSPACE_SETTINGS`. Delete the setting from `pnpm-workspace.yaml`.

### `recursiveInstall` is no longer recognized

pnpm 13 reports `recursiveInstall` as an unrecognized setting. If the running pnpm satisfies the project's pin, `pnpm install` fails with `ERR_PNPM_UNRECOGNIZED_WORKSPACE_SETTINGS`. Delete `recursiveInstall` from `pnpm-workspace.yaml`.

Inside a workspace, commands that default to workspace scope (`install`, `install-test`, `ci`, `update`, `outdated`, `dedupe`, `prune`, `why`, `peers`, and at the workspace root `list`, `ll`, and `licenses list`) now select all workspace projects by default. With `sharedWorkspaceLockfile: false`, `pnpm peers` run inside a workspace member still checks only that member; pass `-r` to check the whole workspace. Elsewhere, pass `--no-recursive` to select only the current project, or `--filter "{.}..."` to select the current project and its workspace dependencies.

### Settings deprecated in pnpm 12 are removed

pnpm 13 does not read the settings below. pnpm 12 warns about each one in `pnpm-workspace.yaml`. pnpm 13 reports it as an unrecognized setting and names its replacement. If the running pnpm satisfies the project's pin, `pnpm install` fails with `ERR_PNPM_UNRECOGNIZED_WORKSPACE_SETTINGS`. pnpm 13 also ignores these settings in the global `config.yaml` and in `.npmrc`. `PNPM_CONFIG_AUDIT_LEVEL` and `PNPM_CONFIG_NODE_PACKAGE_MAP_TYPE` still work, because they are the environment form of `audit.level` and `nodePackageMap.type`. The other settings' environment variables are ignored.

| Setting | Replacement |
| --- | --- |
| `auditConfig` | [`audit.ignore`](./cli/audit.md#auditignore), holding the `ignoreGhsas` list |
| `auditLevel` | [`audit.level`](./cli/audit.md#auditlevel) |
| `catalogPrune`, `cleanupUnusedCatalogs` | [`unused: prune`](./settings/other.md#catalogentries-and-catalogunused) in each catalog to prune, with the catalog's packages under `entries`. If the setting was `false`, or the file also sets `catalog.unused`, remove it. |
| `dedupePeerDependents` | None. Delete it. [Peers come only from the project](#peers-come-only-from-the-project) shows how to keep one instance of a package across projects. A frozen install fails on a lockfile that records `dedupePeerDependents: true`. pnpm 12 records it only with `lockfile.format: v13` or `lockfile.includeResolutionSettings`. Run `pnpm install --no-frozen-lockfile` to resolve it again. |
| `dedupePeers` | None. Delete it. A frozen install fails on a lockfile resolved with `dedupePeers: true`. Run `pnpm install --no-frozen-lockfile` to resolve it again. |
| `enableGlobalVirtualStore` | [`virtualStoreType`](./settings/node-modules.md#virtualstoretype): `global` for `true`, `project` for `false` |
| `ignoredOptionalDependencies` | [`overrides`](./settings/dependency-resolution.md#dependency-type-selectors) with `"<name>:optional": "-"` for each name or glob. An override has no `!` exception, so replace a `!` entry by listing the packages its glob should still remove. A frozen install fails on a lockfile that still records a non-empty list. Run `pnpm install --no-frozen-lockfile` to resolve it again. |
| `namedRegistries` | [`prefix`](./registries.md#prefix) in the registry's `registries` entry, as a list if several prefixes name one registry |
| `nodeExperimentalPackageMap` | [`nodePackageMap.mode`](./settings/node-modules.md#nodepackagemapmode): `load` for `true`, `off` for `false`. The `--node-experimental-package-map` flag is removed too. |
| `nodePackageMapType` | [`nodePackageMap.type`](./settings/node-modules.md#nodepackagemaptype) |
| `peerDependencyRules` | [`overrides`](./settings/dependency-resolution.md#overriding-peer-dependencies) with `:peer`: `"<peer>:peer": "-"` for an `ignoreMissing` entry, a wider range for an `allowedVersions` or `allowAny` entry. These overrides change the declared peer dependencies, not only what pnpm reports. |
| `registrySupportsTimeField` | [`supportsTimeField`](./registries.md#supportstimefield) in the registry's `registries` entry |
| `sideEffectsCacheReadonly` | [`sideEffectsCache: { write: false }`](./settings/build.md#sideeffectscache) if it was `true`. The `--side-effects-cache-readonly` flag is removed too. |
| `updateConfig` | [`update`](./settings/dependency-resolution.md#updateignoredeps), with `ignoreDependencies` renamed to `ignoreDeps` |
| `warnUnusedOverrides` | [`overrides.unused`](./settings/dependency-resolution.md#overridesrules-and-overridesunused): `warn` for `true`, `ignore` for `false`, with the selectors under `overrides.rules` |

### Each catalog sets its own `unused` policy

`catalog.unused: prune` now prunes only the default catalog. To prune a named catalog, put its packages under `entries` and set `unused: prune` next to them, as shown in [`catalog.entries and catalog.unused`](./settings/other.md#catalogentries-and-catalogunused).

An `include` list no longer accepts the `catalog.unused`, `overrides.unused`, and `permissions.unused` selectors. Delegating a catalog, `overrides`, or `permissions` delegates its `unused` policy too. Remove these selectors, and move each policy into the file that owns its package map.

### Global commands ignore the `pnpm-workspace.yaml` in the pnpm home

Commands that act on [global packages](./global-packages.md), such as `pnpm add -g`, no longer read settings from a `pnpm-workspace.yaml` in the pnpm home directory. pnpm prints a warning if the file exists. Move settings for global packages under [`globalPackagesConfig`](./configuring.md#settings-for-global-packages) in the global `config.yaml`. Move machine settings, such as `storeDir` and [`globalShims`](./settings/other.md#globalshims), to the top level of that file. Then delete the `pnpm-workspace.yaml` from the pnpm home.

### `pnpm pack` and `pnpm publish` refuse unlisted `.env` files

pnpm 12 warned when a tarball included a `.env` or `.env.<name>` file that no entry of the `files` field in `package.json` names. pnpm 13 fails with `ERR_PNPM_PACK_UNLISTED_DOTENV` instead. Only an entry that spells out the file's path counts, not a glob such as `.env*`. List the file by its path in `files` to publish it on purpose. To leave it out, add a negated entry such as `!dist/.env` to `files`, or exclude it in `.npmignore` or `.gitignore` if the package has no `files` field. See [Files included in the tarball](./cli/pack.md#files-included-in-the-tarball).

### Projects use the global virtual store

By default, pnpm links dependencies from the [global virtual store](./global-virtual-store.md) under `<store-path>/links`, unless [`globalVirtualStoreDir`](./settings/node-modules.md#globalvirtualstoredir) overrides that location. With this default, `node_modules/.pnpm` no longer holds the packages. Tools that read packages from `node_modules/.pnpm`, or that copy `node_modules` to another machine, can break. Set [`virtualStoreType: project`](./settings/node-modules.md#virtualstoretype) in `pnpm-workspace.yaml` to keep packages inside the project. pnpm 13 no longer reads `enableGlobalVirtualStore`, so replace `enableGlobalVirtualStore: false` with `virtualStoreType: project`.

### `pnx --shell-mode` requires `--package`

[`pnx --shell-mode`](./cli/pnx.md#--shell-mode--c), or `-c`, fails without `--package`. pnpm 12 took the first argument as the package to install. Name the package with `--package`, and call its command in the script:

| pnpm 12 | pnpm 13 |
| --- | --- |
| `pnx -c cowsay hi` | `pnx --package cowsay -c cowsay hi` |

A runtime named with `--package` installs the npm package that shares its name, except for `bun`, which pnpm also provisions as a package manager. For `node` and `deno`, spell the release with the [`runtime:` protocol](./cli/runtime.md): `pnx --package node@runtime:22 -c node --version`.

`pnpm create --shell-mode` still takes the starter kit name as its first argument.

### A filter that matches no project fails

[`failIfNoMatch`](./workspaces.md#failifnomatch) is on by default. A command exits with code 1 when its `--filter` or `--filter-prod` selectors match no project. If a script expects such a command to succeed, pass `--no-fail-if-no-match` to it or set `failIfNoMatch: false` in `pnpm-workspace.yaml`. A recursive command without a filter that selects no project still succeeds, even with `--fail-if-no-match`.

### `pnpm-lock.yaml` uses the `v13` format

pnpm 13 writes `pnpm-lock.yaml` in the [`v13` format](./settings/store.md#lockfileformat), and a regular install converts a `v9` lockfile. Older pnpm versions may fail to read the converted lockfile, so update pnpm everywhere the project installs, CI included. Update tools that parse the lockfile to read the new format.

Remove `lockfile.format: v9` and `lockfile.includeResolutionSettings` from `pnpm-workspace.yaml`. pnpm 13 rejects both. The lockfile always records `autoDedupe`, `dedupeInjectedDeps`, and `linkWorkspacePackages`.

### `pnpm deploy` writes the published `package.json`

[`pnpm deploy`](./cli/deploy.md#what-the-deployed-project-gets) writes the `package.json` of the deployed project and of each workspace project it installs that has one, the way `pnpm pack` writes it. The fields that [`publishConfig`](./package_json.md#publishconfig) overrides, such as `main`, `exports`, and `bin`, take their published values. Those workspace projects get versions in place of their `workspace:` and `catalog:` specifiers. If the deployed package runs from files that only the source fields name, such as a `main` of `src/index.ts`, build before you deploy, or move that field out of `publishConfig`. A workspace project whose `workspace:` specifier names a project without a `version` keeps its own `package.json`, and pnpm prints a warning. Add a `version` to the named project to deploy the published form.

### `pnpm add` saves `@types/*` packages in TypeScript projects

[`saveTypes`](./settings/other.md#savetypes) is on for a project whose directory or workspace root has a `tsconfig.json`. In such a project, when `pnpm add` adds a registry package that does not bundle its own types, pnpm also saves the matching `@types/*` package in `devDependencies`. To keep the pnpm 12 behavior, set `saveTypes: false` in `pnpm-workspace.yaml`, or pass `--no-save-types` for a single command.

### `addMissingPeerTypes` is on by default

[`addMissingPeerTypes`](./settings/peer-dependencies.md#addmissingpeertypes) now defaults to `true`. A package that peer-depends on a library also gets the library's `@types` package as an optional peer. This changes the lockfile. `pnpm install --frozen-lockfile` fails with `ERR_PNPM_LOCKFILE_CONFIG_MISMATCH` if the lockfile's `settings` block does not set `addMissingPeerTypes: true`. Run `pnpm install` and commit the lockfile, or set `addMissingPeerTypes: false` in `pnpm-workspace.yaml` to keep the old behavior.

### pnpm saves build approvals under `permissions`

`pnpm approve-builds` and `pnpm add --allow-build` save build decisions under [`permissions`](./settings/build.md#permissions) as `build: true` or `build: false`. Decisions in [`allowBuilds`](./settings/build.md#allowbuilds) still apply, but pnpm warns about them. Move each one to `permissions.<package>.build`. If the package already has a `permissions` decision, keep it and delete the `allowBuilds` entry. pnpm versions before 12.11, including pnpm 11, do not read these entries. Keep an `allowBuilds` entry until every pnpm that installs the project is 12.11 or later.

### `pnpm update`, `pnpm outdated`, and `pnpm licenses list` cover the workspace

Inside a workspace, [`pnpm update`](./cli/update.md) and [`pnpm outdated`](./cli/outdated.md) act on every workspace project, even when run from a member directory. At the workspace root, [`pnpm licenses list`](./cli/licenses.md) reports every workspace project. To update or check only the current project, pass `--no-recursive`, as in `pnpm --no-recursive update`.

### `autoDedupe` is on by default

[`autoDedupe`](./settings/dependency-resolution.md#autodedupe) now defaults to `true`. When one version of a dependency satisfies every range in the workspace, `pnpm install` and `pnpm add` use that version for every project. The next `pnpm install` can drop duplicate versions from the lockfile. `pnpm install --frozen-lockfile` fails with `ERR_PNPM_LOCKFILE_CONFIG_MISMATCH` if the lockfile records `autoDedupe: false`. Run `pnpm install` and commit the lockfile, or set `autoDedupe: false` in `pnpm-workspace.yaml` to keep the old behavior. A lockfile merged from Git branch lockfiles does not record `autoDedupe: true`, so merge it with `pnpm install` before a frozen install.
