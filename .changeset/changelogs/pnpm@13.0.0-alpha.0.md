## 13.0.0-alpha.0

The first pnpm 13 prerelease uses the global virtual store and the `v13` lockfile format by default. Peer dependencies now come only from the project that depends on them, and many deprecated settings are gone. pnpm is no longer published as `@pnpm/exe`.

### Major Changes

#### Installing pnpm

- pnpm is no longer published as `@pnpm/exe`. Install the `pnpm` package. It is the same native executable and needs no Node.js. If you installed `@pnpm/exe` globally with npm, run `npm uninstall -g @pnpm/exe` before `npm install -g pnpm`.

  A globally installed pnpm from v11.0.0 to v11.19.x fails to switch to a project that pins this version, because it looks for `@pnpm/exe`. Update it to v11.20.0 or newer.

- `pnpm setup` and `pnpm self-update` now install `pnpm`, `pn`, `pnpx`, and `pnx` as native shims, the same kind of shim a globally installed Node.js gets. On Windows they are `.exe` files, so a `^` in `--filter "@scope/app^..."` reaches pnpm unchanged in PowerShell and `cmd.exe` [discussion 16305](https://github.com/orgs/pnpm/discussions/16305).

  On Linux and macOS, pnpm now runs the version a project pins in place of the current process, the way the `node` shim runs a pinned Node.js. The project's `pmOnFail` setting and the pin's `onFail` still decide whether pnpm switches.

#### Installing dependencies

- `virtualStoreType` now defaults to `global`. Installs link dependencies from the global virtual store under `<store-path>/links`. Set `virtualStoreType: project` in `pnpm-workspace.yaml` to keep the virtual store in each project's `node_modules/.pnpm`.

- pnpm now writes `pnpm-lock.yaml` in the `v13` format by default. pnpm reads and converts existing `v9` lockfiles to `v13` during installs. Configuring `lockfile.format: v9` now fails.

- A project now gets a peer dependency only from its own dependencies, or from the workspace root's dependencies with `resolvePeersFromWorkspaceRoot`. Another workspace project no longer supplies it. This applies to optional peers too. pnpm no longer recognizes the `projectScopedOptionalPeers` setting [discussion 16666](https://github.com/orgs/pnpm/discussions/16666).

  With `autoInstallPeers: false`, a required peer that another project supplied is now reported as missing. `pnpm peers check` no longer warns about resolved peers that a project does not declare, and its JSON output no longer has the `undeclared` array.

  A lockfile resolved by an earlier pnpm keeps peers that another project supplied until pnpm resolves it again. Run `pnpm dedupe` to apply the new rule right away.

- pnpm now caches a dependency build that changes no files in its package, as it caches any other build. Another install on the same machine reuses the package and does not run its scripts.

  A build whose effect lands outside its package no longer runs in every project. For example, `simple-git-hooks` now sets up git hooks only in the first project on the machine that installs it. pnpm prints no warning for the other projects. List such packages in `sideEffectsCache.exclude` to build them in every project:

  ```yaml
  sideEffectsCache:
    exclude:
      - simple-git-hooks
  ```

- pnpm no longer bundles `node-gyp`. Packages that use it during installation should declare it in their dependencies. For a third-party addon, add the missing dependency with `packageExtensions`.

- The `autoDedupe` setting is now `true` by default.

- The `addMissingPeerTypes` setting is now `true` by default.

#### Removed settings and commands

- pnpm no longer reads these deprecated settings: `auditConfig`, `auditLevel`, `catalogPrune`, `cleanupUnusedCatalogs`, `dedupePeerDependents`, `dedupePeers`, `enableGlobalVirtualStore`, `ignoredOptionalDependencies`, `namedRegistries`, `nodeExperimentalPackageMap`, `nodePackageMapType`, `peerDependencyRules`, `registrySupportsTimeField`, `sideEffectsCacheReadonly`, `updateConfig`, and `warnUnusedOverrides`. A `pnpm-workspace.yaml` that sets one gets the unrecognized-setting warning, which names the replacement. If the running pnpm satisfies the project's `packageManager` pin, the command fails with `ERR_PNPM_UNRECOGNIZED_WORKSPACE_SETTINGS`. The `--node-experimental-package-map` and `--side-effects-cache-readonly` flags are removed too. The migration guide lists each replacement.

  A lockfile resolved with `dedupePeers: true` or `dedupePeerDependents: true`, or one that records a non-empty `ignoredOptionalDependencies` list, is out of date. A frozen install fails on it until `pnpm install --no-frozen-lockfile` resolves it again.

- `onlyBuiltDependencies`, `onlyBuiltDependenciesFile`, `neverBuiltDependencies`, and `ignoredBuiltDependencies` are now reported as unrecognized settings, with `allowBuilds` named as their replacement. If the running pnpm satisfies the project's pin, `pnpm install` fails with `ERR_PNPM_UNRECOGNIZED_WORKSPACE_SETTINGS`.

- `useBetaCli`, `enablePnp`, `npmPath`, and `unsafePerm` are now reported as unrecognized settings. pnpm no longer sets `TMPDIR` for lifecycle scripts. Before, with `unsafePerm: false`, the default when running as root, most lifecycle scripts got the package's `node_modules/.tmp` directory. The `--unsafe-perm` flag is still accepted and has no effect.

- pnpm no longer recognizes the `scriptsPrependNodePath` setting. If the running pnpm satisfies the project's `packageManager` pin, a `pnpm-workspace.yaml` that sets it fails with `ERR_PNPM_UNRECOGNIZED_WORKSPACE_SETTINGS`. Otherwise pnpm warns about it. Remove the setting from your configuration.

- An `overrides` value that starts with `$`, such as `"$foo"`, now fails with `ERR_PNPM_OVERRIDE_VERSION_REFERENCE`. Define the version in a catalog and reference it with `catalog:` from both the dependency and the override.

- Removed `pnpm env`. Use `pnpm runtime set node <version> -g` to install Node.js, `pnpm runtime unset node -g` to remove every installed version, and `pnpm view node versions` to list its versions. `pnpm env` now fails with `ERR_PNPM_ENV_REMOVED`.

#### Authentication and global configuration

- pnpm now fails with `ERR_PNPM_UNSCOPED_AUTH` when a `.npmrc`, `auth.ini`, or the command line sets `_authToken`, `_auth`, `username`, `_password`, `tokenHelper`, `cert`, or `key` without a registry URL in the key. The error names the key to write, such as `//registry.npmjs.org/:_authToken`. Before, pnpm sent the setting to the registry declared in the same file, or to npmjs, and printed a deprecation warning.

- Tokens under `_auth` in the global `config.yaml` no longer decide where packages resolve from. A `"@"` token no longer makes its registry the default, and an `"@org"` token no longer routes `@org/*` packages. Declare those routes under `registries` in the same file. The `pnpm_config__auth` environment variable still routes packages as before [pnpm/tasks#185](https://github.com/pnpm/tasks/issues/185).

  `pnpm login --scope` now keeps the scope's tokens for other registries in `_auth`.

  The `registry` and `registries` settings in the global `config.yaml` now also choose where `pnpm self-update` and the download of a project's pinned pnpm version resolve from.

- Commands that act on global packages, such as `pnpm add -g`, no longer read settings from a `pnpm-workspace.yaml` in the pnpm home directory. pnpm prints a warning when that file exists. Move its settings to the global `config.yaml`: settings for global packages go under `globalPackagesConfig`, and machine settings such as `storeDir` go at the top level. `globalShims` is now read only from the global `config.yaml` and the `PNPM_CONFIG_GLOBAL_SHIMS` environment variable [pnpm/tasks#321](https://github.com/pnpm/tasks/issues/321).

- A relative `storeDir` in the global `config.yaml` is now an error. Use an absolute path or one that starts with `~/`. `pnpm config set --global storeDir` refuses a relative path too [pnpm/tasks#290](https://github.com/pnpm/tasks/issues/290).

#### Commands

- The `failIfNoMatch` setting is now on by default. A command fails with exit code 1 when its filters match no project. Pass `--no-fail-if-no-match` or set `failIfNoMatch: false` to turn off this error.

  A recursive command without a filter that selects no project, such as `pnpm -r run build` in a workspace whose only project is the root, is not an error.

- `pnpm update` now updates dependencies across the workspace by default, even from a member directory. Use `pnpm --no-recursive update` to update only the current project.

  `pnpm outdated` checks all workspace projects by default. Use `--no-recursive` to check only the current project.

  `pnpm licenses list` reports licenses across the workspace when run at the root. Inside a member directory it reports that project's licenses.

- `pnpm pack` and `pnpm publish` now fail with `ERR_PNPM_PACK_UNLISTED_DOTENV` when the tarball would include a `.env` or `.env.<name>` file that the `files` field of `package.json` does not list by its path. Before, they only printed a warning, and a glob such as `.env*` in `files` also silenced it. `.env.example`, `.env.sample`, and `.env.template` are still packed [#7826](https://github.com/pnpm/pnpm/issues/7826).

- `pnpm deploy` now writes the `package.json` of the deployed project and of each workspace project it installs the way `pnpm pack` writes it. The `publishConfig` overrides, such as `main`, `exports`, and `bin`, are applied, and the `workspace:` and `catalog:` specifiers of the installed workspace projects become versions [#6693](https://github.com/pnpm/pnpm/issues/6693).

- `pnpm add` now saves available `@types/*` packages in `devDependencies` in TypeScript projects. pnpm treats a project as TypeScript if its directory or the workspace root contains a `tsconfig.json`. Set `saveTypes` to `true` or `false`, or pass `--save-types` or `--no-save-types`, to choose for every project.

- Build approvals from `pnpm approve-builds` and `pnpm add --allow-build` now use `permissions`. Existing `allowBuilds` decisions still work. pnpm moves an entry when a new decision is saved for that package. pnpm warns when `allowBuilds` contains a decision [pnpm/tasks#118](https://github.com/pnpm/tasks/issues/118).

- Each catalog in `pnpm-workspace.yaml` now sets its own `unused` policy. A named catalog takes the same form as the default one, with its packages under `entries` and `unused: prune` next to them. `catalog.unused: prune` now prunes only the default catalog.

  An `include` list no longer accepts the `catalog.unused`, `overrides.unused`, and `permissions.unused` selectors. Delegating a catalog, `overrides`, or `permissions` also delegates its `unused` policy.

### Minor Changes

- The `prefix` of a `registries` entry in `pnpm-workspace.yaml` can now be a list, for a registry that several prefixes address, such as `prefix: [work, zeta]`.

### Patch Changes

- Removing a setting, catalog entry, or override from `pnpm-workspace.yaml` no longer changes the value of a multi-line setting written above it. Removing the last catalog entry or override no longer leaves the file ending in a blank line.

- `pnpm deploy --offline` no longer fails with `ERR_PNPM_NO_OFFLINE_META` when the lockfile binds an optional peer to a package from elsewhere in the dependency graph. pnpm now reads that peer from the store, as it does for the rest of the locked graph [#18832](https://github.com/pnpm/pnpm/issues/18832).

- On Windows, `@pnpm/napi` calls no longer hang after a `Ctrl+C` that the Node.js process survives, such as one handled by a `SIGINT` listener. Writes of the lockfile and other files then finish or fail.

- `pnpm install` now adds a new workspace project that has no dependencies to `pnpm-lock.yaml` when `autoDedupe` or `pnprServer` is set.

- `pnpm install` now also upgrades a locked direct dependency when the raised peer requirement comes from a dependency of a new or changed dependency. pnpm already did this when the new or changed dependency declared the peer itself [#18680](https://github.com/pnpm/pnpm/issues/18680).

- A git-hosted dependency that is built on install, such as one with a `prepare` script, now keeps its `bundleDependencies`. `pnpm pack` of a git repository now packs them too.

- `pnpm sbom --split` in a workspace with a lockfile per project now reads each project's dependencies from that project's own install, including a project whose `packageConfigs` entry sets its own `modulesDir`. Before, a `file:` dependency such as `file:../lib` could be reported with the license and other metadata of another project's `lib`.

- `pnpm dlx` no longer reuses a cached install when the `supportedArchitectures` axes name the same platforms in a different order.

- When a `package.json` script replaces a built-in command such as `pnpm deploy` or `pnpm rebuild`, the script now receives the options typed after the command name, such as `--dry-run` [#18827](https://github.com/pnpm/pnpm/issues/18827).

- `pnpm version -r` now keeps an intent file shared by packages released in separate runs until each earlier release's published notes or `CHANGELOG.md` contain its entry. Before, a published version without that entry let pnpm delete the file and lose the entry. For a package that publishes its notes to a separate registry, pnpm now checks that registry.

- The notice that `pnpm add -g` and `pnpm update -g` print for packages awaiting approval now names `pnpm approve -g`. It named `pnpm approve`, which reviews the project in the current directory.
