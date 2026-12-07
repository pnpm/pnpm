## 12.28.0

This release installs `aqua:` and `gh-release:` tools globally, shows progress while pnpm resolves peer dependencies, and warns about settings that pnpm 13 will not read. It carries a security fix for a stack overflow that crafted JSON could trigger.

### Minor Changes

- `pnpm add -g` installs `aqua:` and `gh-release:` tools, such as `pnpm add -g just@aqua:casey/just`. Their commands are linked into the global bin directory as executables, and `pnpm update -g`, `pnpm remove -g`, `pnpm list -g`, and `pnpm outdated -g` handle them.

- pnpm now warns about settings in `pnpm-workspace.yaml` that pnpm 13 will not read, and names what to use instead. The deprecated settings are `auditConfig`, `auditLevel`, `catalogPrune`, `cleanupUnusedCatalogs`, `dedupePeerDependents`, `dedupePeers`, `enableGlobalVirtualStore`, `ignoredOptionalDependencies`, `namedRegistries`, `nodeExperimentalPackageMap`, `nodePackageMapType`, `peerDependencyRules`, `registrySupportsTimeField`, `sideEffectsCacheReadonly`, `updateConfig`, and `warnUnusedOverrides`. They still work in pnpm 12.

- pnpm now shows "Resolving peer dependencies..." below the install progress line while it resolves peer dependencies. In a large workspace this can take several seconds after the resolved count stops changing. The ndjson reporter marks this phase with the new `peer_resolution_started` and `peer_resolution_done` stages.

- Added the `versioning.publishedPrivatePackages` setting. `pnpm version -r` treats the private packages it lists as published. It checks the registry for their first release and stores their changelog sections according to `versioning.changelog.storage`.

### Patch Changes

#### Security

- Fixed a stack overflow in pnpm and pnpr that crafted JSON, such as a malicious registry response, could trigger by bypassing the JSON nesting limit ([RUSTSEC-2026-0650](https://rustsec.org/advisories/RUSTSEC-2026-0650)).

- In a WebContainer and on other hosts without Linux's `/proc/self/fd`, pnpm now fails the command if a directory is moved or replaced while pnpm copies a parent directory's group permissions to it. pnpm then tries to restore the directory's original permissions [pnpm/tasks#63](https://github.com/pnpm/tasks/issues/63).

- The default reporter now strips control characters from the project path it prints before a progress line or a warning. A directory name can no longer add lines or escape sequences to the install output.

#### Installing packages

- Fixed `pnpm add` and `pnpm pack <spec>` crashing on a package whose registry metadata has an empty `integrity`. pnpm now checks the tarball against the `shasum` in the metadata when there is one.

- pnpm no longer crashes on a version range that puts a wildcard after an operator, such as `=*` or `~*`. It reads these ranges as any version, as npm does. `^*` now matches any version as well, and `>*` matches none.

- `pnpm add <name>@<path>` and `pnpm update <name>@<path>` save the path with the `link:` protocol again, or `file:` for a tarball or an injected directory. A bare path could make the next `pnpm install` reject the lockfile pnpm had just written [#18700](https://github.com/pnpm/pnpm/issues/18700).

- `pnpm install` with `supportedArchitectures.fetch` set to `current` or omitted now accepts a host that `supportedArchitectures.resolve` lists with a floor, such as `linux-x64-manylinux_2_28` on a Linux x64 glibc machine [#18711](https://github.com/pnpm/pnpm/issues/18711).

- An install that fails with `ERR_PNPM_PEER_DEP_ISSUES` under `strictPeerDependencies` no longer saves `pnpm-lock.yaml`. Repeating the install fails again. An install with `--frozen-lockfile` fails because the lockfile no longer matches `package.json` [#18727](https://github.com/pnpm/pnpm/issues/18727).

- When a new or changed dependency requires a newer version of a peer that the project depends on directly, `pnpm install` now upgrades that locked direct dependency within the project's declared range. If satisfying the peer would require a downgrade, pnpm keeps the locked version and reports the unmet peer [#18680](https://github.com/pnpm/pnpm/issues/18680).

- `pnpm install` no longer uses much more memory when convergence overrides such as `"pkg@": "1.0.0"` are set and many dependencies declare different ranges of the overridden package. The stale convergence override warning also ignores the ranges that dependencies declare in their `devDependencies`. An old range there no longer hides a stale override [#18742](https://github.com/pnpm/pnpm/issues/18742).

- `pnpm dedupe` reads registry metadata from the cache, as `pnpm install` does. It no longer requests the metadata of every locked version on each run. Against a registry that sends no `ETag` or `Last-Modified`, such as Azure Artifacts, each of those requests downloaded the full package metadata [#17758](https://github.com/pnpm/pnpm/issues/17758).

  A `deprecated` notice in the lockfile can now be as old as the cached metadata. Run `pnpm audit deprecations` for current notices.

#### Running scripts

- With the global virtual store, an entry point in a `"type": "module"` package now stays with the ESM loader that resolved it. `node --loader=ts-node/esm src/index.ts` runs again in a script [#18736](https://github.com/pnpm/pnpm/issues/18736).

- When a recursive or parallel run bails, a script that started at the same moment now gets `SIGTERM` and the two-second grace, like the other running scripts. pnpm used to kill it at once with `SIGKILL`.

- The experimental store loader now bundles `enhanced-resolve` 5.27.2. Module resolution no longer hangs on alias cycles or symlink loops, and no longer overflows the stack on deep paths.

#### Commands

- `pnpm audit --ignore` and `pnpm audit --ignore-unfixable` now print the advisories that remain after saving the ignored IDs, and `--json` works with them. The command could exit with code 1 without showing which vulnerabilities caused it [#18704](https://github.com/pnpm/pnpm/issues/18704).

  `pnpm audit --ignore` now creates an `audit.ignore` list in a `pnpm-workspace.yaml` that has no ignore list yet. A file that already has `auditConfig.ignoreGhsas` keeps using it.

- `pnpm pack -r`, `pnpm publish -r`, and `pnpm version -r` now check every workspace project's `engines`, `os`, `cpu`, and `libc` before running the projects' lifecycle scripts, the workspace root included. An incompatible `engines.pnpm` fails the command, an incompatible `engines.node` warns unless `engineStrict` is set, and an unsupported platform warns [pnpm/tasks#299](https://github.com/pnpm/tasks/issues/299).

- `pnpm sbom` now includes the license, description, and other package metadata when the global virtual store is enabled [#18737](https://github.com/pnpm/pnpm/issues/18737).

- When several release assets fit a platform, a `gh-release:` dependency now prefers the ones whose names start with the dependency's name. A repository that releases several tools side by side can be installed once per tool, each under the tool's name.

- `pnpm version -r` now deletes an intent file whose packages released in separate runs when `versioning.changelog.storage` is `registry`. Such a file was kept forever.

#### Platforms

- On Windows, the `pnpm`, `pn`, `pnpx`, and `pnx` commands of a `pnpm` dependency now run through Node.js when its build script was blocked. The `.cmd` shims failed with "is not recognized as an internal or external command" [#18747](https://github.com/pnpm/pnpm/issues/18747). `node_modules/.bin/pnpm` also runs under Cygwin and under Git Bash and other MSYS shells with argument conversion turned off by `MSYS_NO_PATHCONV=1` or `MSYS2_ARG_CONV_EXCL` [#18751](https://github.com/pnpm/pnpm/issues/18751).

- The `@pnpm/wasm` build of pnpm no longer treats piped or redirected output as a terminal. Output sent to a file or a pipe has no progress redraws or colors, as with the native build [#18734](https://github.com/pnpm/pnpm/issues/18734).

- `get-pnpm` now stops with a clear error when asked to install a pnpm version below 12 on arm64 musl Linux, such as Alpine on ARM. npm has no working executable of those versions for that platform. The error suggests running `npx get-pnpm 12` [#10443](https://github.com/pnpm/pnpm/issues/10443).
