## 13.0.0-alpha.1

### Major Changes

- `pnx --shell-mode` now fails unless `--package` names the package to install. The command argument is always run as a shell script. Replace `pnx -c cowsay hi` with `pnx --package cowsay -c cowsay hi`. To run a shell command without installing a package, use `pnpm exec --shell-mode`.

- An override now also applies to a dependency that installs the overridden package under an `npm:` alias. With `overrides: { foo: "2.0.0" }`, a dependency declared as `"foo-cjs": "npm:foo@^1.0.0"` resolves `foo@2.0.0` under the same alias. Earlier, an override matched such a dependency only by the alias name, so a vulnerable version installed under an alias stayed in place.

  An override that names the alias takes precedence. To keep an aliased copy on its own version, add an override for the alias, such as `foo-cjs: "npm:foo@1.9.0"` [#18903](https://github.com/pnpm/pnpm/issues/18903).

- pnpm no longer reads the `recursiveInstall` setting. A `pnpm-workspace.yaml` that sets it gets the unrecognized-setting warning. If the running pnpm satisfies the project's `packageManager` pin, the command fails with `ERR_PNPM_UNRECOGNIZED_WORKSPACE_SETTINGS`. Pass `--filter "{.}..."` to select the current project and its workspace dependencies, or `--no-recursive` to select only the current project.

### Minor Changes

- You can now group `minimumReleaseAge` and its related settings under `agePolicy`. For example, `agePolicy: 7d` is equivalent to `minimumReleaseAge: 10080`. The existing setting names still work. The defaults are unchanged.

- pnpm now warns when `pnpm-workspace.yaml` sets `hoist`, `hoistPattern`, `publicHoistPattern`, `shamefullyHoist`, or `hoistingLimits`. The settings still apply. The warning explains how to migrate each setting or when to remove it for your linker.

- `pnpm doctor` now warns about project-aware global shims that are missing or run another pnpm.

- `pnpm install --frozen-lockfile` and `pnpm ci` now fail with `ERR_PNPM_LOCKFILE_MERGE_CONFLICT` if `pnpm-lock.yaml` has Git conflict markers. This includes installs in CI, where the lockfile is frozen by default. Run `pnpm install --no-frozen-lockfile` to merge the conflicts.

  Fixed `pnpm install` printing "Already up to date" and leaving the conflict markers in place after an earlier frozen install had accepted them.

- You can now group fetch settings under `fetch`. Set `retries`, `timeout`, and `warn` together. Use `retries: 3` to set the number of retries, or a mapping with `max`, `factor`, `minDelay`, and `maxDelay`. Timeouts and delays accept durations such as `500ms`, `10s`, or `1min`. Set `slowRequest` and `slowDownload` under `warn` to choose when pnpm warns about a slow request or download. `slowDownload` accepts speeds such as `50KiB/s` or `1MiB/s`. The flat setting names still work.

- You can now group the settings for `pnpm init` under an `init` section in `pnpm-workspace.yaml`. The section accepts `type`, `packageManager`, `version`, `license`, and `author` with `name`, `email`, and `url`. The existing setting names still work. If a file sets both, the value in the `init` section is used.

- You can now group package trust settings under `trustPolicy`. Set `mode`, `ignoreAfter`, `exclude`, and `unused` together. The time window accepts durations such as `30d`. Use `unused: warn` to report unused exclusions or `unused: prune` to remove them. The scalar mode and flat settings still work.

  Pruning the last `trustPolicyExclude` entry now leaves an empty list to keep inherited exclusions inactive.

- When scripts fail, `pnpm run` with `--no-bail` or `bail: false` now exits with the highest exit code of the scripts that failed. It exited with code 1 for every failure. This applies to a run in a single project and to recursive and filtered runs [#19407](https://github.com/pnpm/pnpm/pull/19407).

- `minimumReleaseAgeExcludePrune: true` and `agePolicy.unused: prune` now also remove an exact version from the exclusion list once it is older than `minimumReleaseAge`. pnpm keeps the entry if it cannot determine when the version was published. An install with a frozen lockfile does not remove versions because of their age [#19445](https://github.com/orgs/pnpm/discussions/19445).

- Added `--gather-license-texts` to `pnpm sbom --sbom-format cyclonedx`. The flag attaches the license texts found in each installed package as CycloneDX license evidence on the dependency's component. The declared license stays unchanged. A package without a license file, and a run with `--lockfile-only`, produces no evidence [#18413](https://github.com/pnpm/pnpm/discussions/18413).

- Added an experimental `scanner` export to the pnpmfile. A Node.js-compatible scanner that implements version 1 of Bun's Security Scanner API can block dependency installs before linking.

- Added `pnpm shim repair`. It makes existing project-aware global shims run the current pnpm after an upgrade through Homebrew or another external installer, and restores shims whose executable is missing. Shim targets and settings stay unchanged.

### Patch Changes

- Fixed `pnpm add bar@catalog:custom` writing an invalid default catalog entry when `catalogMode` is `prefer` or `strict` [#19388](https://github.com/pnpm/pnpm/issues/19388).

- `pnpm add` now skips versions that `trustPolicy: no-downgrade` rejects and saves the newest matching version that passes. Previously, `pnpm add <package>` and `pnpm add <package>@<range>` failed if the newest match was a trust downgrade [#19461](https://github.com/pnpm/pnpm/issues/19461).

  pnpm now prints a warning that names the versions it skipped because of `trustPolicy: no-downgrade`.

- `pnpm audit` now reports an advisory whose severity is missing or unrecognized with the severity `unknown`, and exits with code 1 at every audit level. Previously, the advisory was left out of the report. Severity names from the registry are now matched in any letter case [#19383](https://github.com/pnpm/pnpm/issues/19383).

- Commands such as `pnpm install` and `pnpm add` now name the file when the root `package.json` is not valid JSON. The error only gave the line and column.

- Official pnpm executables now include a list of Rust packages and versions for the target platform. Use `rust-audit-info` to read it without running pnpm.

- Fixed `pnpm install` failing to write a v13 lockfile when many packages shared the same nested peer dependencies [#19390](https://github.com/pnpm/pnpm/issues/19390).

- Workspace projects that use different versions of a peer dependency now each load their own version inside a dependency cycle. One project could load the version of another project.

- Fixed `pnpm -r list --parseable` printing duplicate paths and blank lines when workspace projects use separate lockfiles.

- Fixed `pnpm deploy` omitting dependencies recorded only in the current branch's lockfile when `gitBranchLockfile` is enabled [#19368](https://github.com/pnpm/pnpm/pull/19368).

- `pnpm deploy --frozen-lockfile` now runs the `preResolution` hook before it checks that the lockfile matches the current settings. Previously it failed with `ERR_PNPM_LOCKFILE_CONFIG_MISMATCH` even when the hook brought `pnpmfileChecksum` or another recorded setting up to date [#19415](https://github.com/pnpm/pnpm/issues/19415).

- `pnpm deploy --frozen-lockfile` now deploys the lockfile changes made by the `preResolution` hook. The hook runs once, on the workspace lockfile. It no longer runs again on the lockfile generated in the deploy directory [#19368](https://github.com/pnpm/pnpm/pull/19368).

- `pnpm deploy` no longer leaves a stale `package.yaml` or `package.json5` next to the generated `package.json` in the deployed directory [#19403](https://github.com/pnpm/pnpm/issues/19403).

  When `pnpm deploy` fails outside a workspace, the hint to run `pnpm run deploy` now also appears for projects using `package.yaml` or `package.json5`.

- `pnpm dlx` and `pnx` now run a package whose `bin` entries all point to the same file without asking you to choose a command [#19431](https://github.com/pnpm/pnpm/issues/19431).

- `pnpm dlx` now runs a local package whose manifest is `package.json5` or `package.yaml`. `pnpm edit`, project-aware global shims, and installs also read these formats from package directories.

- `pnpm dlx` no longer reuses a cached package after `minimumReleaseAgeIgnoreMissingTime` changes while `trustPolicy: no-downgrade` is active and `minimumReleaseAge` is off.

- `pnpm install` no longer waits up to 10 minutes for a lock that no process holds. This happened on Windows when pnpm could not remove its own lock directory at the end of an install, for example in a terminal started by a packaged desktop app. pnpm now also prints a warning when it waits for another pnpm process that is replacing packages in the same `node_modules` [#19357](https://github.com/pnpm/pnpm/issues/19357).

- A bin whose shebang sets environment variables, such as `#!/usr/bin/env -S NODE_NO_WARNINGS=1 node`, now gets those variables, and the interpreter flags after them, when it runs through `node_modules/.bin`, `pnpm exec`, or a global command. A `NODE_OPTIONS` that the shebang sets is added to the options pnpm passes [#5170](https://github.com/pnpm/pnpm/issues/5170).

- `pnpm exec` and `pnpm dlx` can now run package binaries on Windows when the path of the project or the cache contains `%` or `^`.

- Sped up installs. On a project with 1,351 packages, reinstalling from the store took 20% to 45% less time, depending on the machine.

- Fixed `pnpm -r list <package> --parseable` omitting a matching workspace dependency when it was visited before its dependents.

- `pnpm add --save-catalog` and `pnpm add --allow-build` no longer corrupt `pnpm-workspace.yaml` after `pnpm config delete` has removed the last entry of `catalog` or `allowBuilds`. The delete leaves `{}` on the line below the key, and the next entry was written above it, so later commands failed with `Failed to parse pnpm-workspace.yaml`.

- On Windows, `readProjectPin` now stops at the directory passed as `root` even when its path uses different capitalization. With `root` set, it no longer picks up a pnpm version from a workspace above that directory [#19472](https://github.com/pnpm/pnpm/pull/19472).

- `npx get-pnpm` now ignores an existing `pnpm-lock.yaml` when the workspace sets `lockfile: false`. It resolves the pnpm version from the range in `devEngines.packageManager` [#14728](https://github.com/pnpm/pnpm/issues/14728).

- `npx get-pnpm` now warns when PowerShell finds a `pnpm.ps1` on PATH before the newly installed pnpm [#19436](https://github.com/pnpm/pnpm/pull/19436).

- On Windows, `npx get-pnpm` no longer warns that its own executable is in the way when `PNPM_HOME` contains a reference such as `%USERPROFILE%`. The uninstall instructions now show the expanded path [#13236](https://github.com/pnpm/pnpm/issues/13236).

- On Windows, `npx get-pnpm` now ignores case in workspace patterns when choosing which pnpm version to install [#19437](https://github.com/pnpm/pnpm/pull/19437).

- `get-pnpm` now installs the pnpm version that the workspace root pins when a `packages` pattern that matches the project contains `.` or `..` segments or repeated slashes, such as `packages/./*`. It did not recognize such a project as part of the workspace.

- Fixed `pnpm install` ignoring version overrides for optional peers declared only in `peerDependenciesMeta` when the package was missing from the store [#19391](https://github.com/pnpm/pnpm/issues/19391).

- In a workspace with a shared lockfile, `pnpm add <pkg>@<version>`, `pnpm update --latest`, `pnpm update --workspace`, and `pnpm remove` now also update the dependencies of the edited project's injected copies in other projects. The copies used to keep the old dependencies, and the next `pnpm install --frozen-lockfile` failed with `ERR_PNPM_OUTDATED_LOCKFILE`.

- `pnpm update --peer` now also moves the peer ranges that `pnpm-lock.yaml` records for injected copies of the updated project. The ranges used to stay behind, and the next `pnpm install --frozen-lockfile` failed with `ERR_PNPM_OUTDATED_LOCKFILE`. A plain `pnpm update` failed the same way with `lockfile.format: v13`.

  In a workspace with a shared lockfile, the `package.json` inside an injected copy now also gets the changes that `pnpm add`, `pnpm update`, and `pnpm remove` save.

- An install that follows a failed or interrupted install now removes the packages that the unfinished install linked into `node_modules` and the lockfile does not list. `pnpm install --force` removes such leftovers too [#19426](https://github.com/pnpm/pnpm/issues/19426).

  The `afterAllResolved` hook now runs before pnpm links packages. When the hook throws, `node_modules` keeps its packages as they were.

- Commands that edit `package.json5` now follow the trailing comma style of the file when they add an entry to a one-line object. They also keep the layout of a file that has an unquoted key such as `null_value`.

- Commands that remove a key from `package.json`, such as `pnpm remove` and `pnpm pkg delete`, now keep the other keys in their order. Previously the last key moved to the place of the removed one, which could change how Node.js resolves the conditions in `exports` [#19359](https://github.com/pnpm/pnpm/issues/19359).

- Fixed `pnpm licenses list` ignoring the current branch's lockfile when `gitBranchLockfile` is enabled.

- Fixed `pnpm list --lockfile-only` omitting dependencies recorded only in the current branch's lockfile when `gitBranchLockfile` is enabled. `pnpm why` now also finds them when `node_modules` is absent [#19420](https://github.com/pnpm/pnpm/pull/19420).

- Fixed `pnpm list --lockfile-only` reporting unsaved packages found in `node_modules`.

- With `trustLockfile: true` or `minimumReleaseAge: 0`, `pnpm add` and `pnpm install` after a `package.json` change no longer download registry metadata for locked packages that are already in the store. In a project with 1,135 locked packages and an empty metadata cache, `pnpm add` went from 214 requests to 2.

- `pnpm update --no-save` now lists the packages that are too young when `minimumReleaseAgeStrict` refuses the update [#19361](https://github.com/pnpm/pnpm/issues/19361).

- Fixed `pnpm --filter "app[HEAD~1]"` selecting unrelated packages when all their changes matched `--test-pattern`.

- `pnpm update --no-save <pkg>@<version>` now checks the requested version against the catalog range of a `catalog:` dependency, or against the range behind an `npm:` or `jsr:` alias. A version inside the range is locked without a misleading "Ignoring" warning. A version outside the range is skipped with a warning [#19489](https://github.com/pnpm/pnpm/issues/19489).

- `pnpm deploy --offline` no longer fails with `ERR_PNPM_NO_OFFLINE_META` for the dependencies of an automatically installed peer, such as Vite installed through Vitest. pnpm now takes them from the lockfile [#19409](https://github.com/pnpm/pnpm/issues/19409).

- `pnpm deploy` now keeps the locked dependencies of a `workspace:` or `file:` package when the deploy directory changes the relative path to that package. An offline deploy with a per-project lockfile or `--legacy` failed with `ERR_PNPM_NO_OFFLINE_META` in this case [#19408](https://github.com/pnpm/pnpm/issues/19408).

- `pnpm install --frozen-lockfile` now accepts the lockfile that `pnpm install` writes when a workspace project sets `publishConfig.directory` to a directory outside the project, such as `../../dist/lib`. It used to fail with `ERR_PNPM_OUTDATED_LOCKFILE` when the `package.json` in that directory differed from the one in the project.

- Fixed `pnpm pack` including Git branch lockfiles from the package root in the tarball [#19377](https://github.com/pnpm/pnpm/pull/19377).

- Sped up `pnpm store prune`. Removing 41,244 files now takes 1.3 seconds on macOS, down from 2.2 seconds.

- A package that brings its own copy of a peer dependency now shares that copy with its dependencies when the copy in the project uses different peer dependencies. The dependencies could load a version that the package does not provide, or one that only another workspace project has.

- In a project that pins an installed pnpm version, commands no longer wait while another project looks up its pinned version or while `pnpm store prune` cleans the project store. They used to wait silently, for up to 5 minutes in the first case [#19379](https://github.com/pnpm/pnpm/issues/19379).

  pnpm now prints a warning when a command waits more than 5 seconds for `pnpm store prune`, or for another process that looks up the same pnpm version.

- `pnpm pkg` and `pnpm config` now accept scoped package names and keys with colons in dot-separated paths, such as `dependencies.@babel/core` and `scripts.build:prod`. `pnpm pkg`, `pnpm config set`, and `pnpm config delete` now reject an unquoted key that contains a space, such as `scripts.build prod`. They used to read such a key as two nested fields.

- `pnpm store prune` no longer fails with `ERR_PNPM_STORE_DIR_PRUNE_READ_MARK_DIR` when a project's `node_modules` has lost its files but kept its symlinks [#19371](https://github.com/pnpm/pnpm/issues/19371).

- pnpm now quotes a name or value that contains a comma or a bracket when it adds it to a setting written inline in `pnpm-workspace.yaml`, such as `catalog: {}`. Previously, the entry was split at the comma or bracket.

- When a script fails, `pnpm -r run` and `pnpm --filter <selector> run` now exit with the exit code of that script, as `pnpm run` does in a single project. They exited with code 1 for every failed script.

- When `minimumReleaseAgeStrict` is in effect, `pnpm install` no longer downloads a version that is too new before it rejects the version or asks you to approve it. pnpm still downloads the version early if it needs the archive to write the lockfile, for example when the registry provides no integrity [#19448](https://github.com/pnpm/pnpm/issues/19448).

- `minimumReleaseAgeExclude` entries approved during an install now go to the workspace's `pnpm-workspace.yaml`. A workspace with `sharedWorkspaceLockfile: false` or a separate `lockfileDir` wrote them to a new `pnpm-workspace.yaml` next to the member's lockfile.

- Fixed `pnpm repo` opening a subgroup instead of the project for repository names such as `gitlab:group/subgroup/project`.

- On Windows, a failed `pnpm add -g`, `pnpm update -g`, or `pnpm remove -g` no longer stops pnpm from updating the `.exe` of a global package afterwards.

- `pnpm install --frozen-lockfile` now makes fewer registry requests when checking `minimumReleaseAge` after a dependency changes [#19406](https://github.com/orgs/pnpm/discussions/19406).

- On Windows, `pnpm run` now passes an argument such as `%OS:a=b%` to the script unchanged. `cmd` could replace it with the value of the variable.

- `pnpm add` now applies `--save-exact`, `--save-prefix`, and `--tilde` to a dependency that is already in `package.json`. For example, `pnpm add -E prettier` replaces `^3.10.3` with `3.10.3` [#19457](https://github.com/pnpm/pnpm/issues/19457).

- Fixed `pnpm sbom --filter` and `pnpm sbom --split` omitting the CycloneDX development marker when another project uses the same package at runtime.

- Fixed `pnpm sbom` listing the root package twice when a workspace project depends on it. SPDX dependency links now point back to the root package.

- `pnpm setup` now updates the fish configuration when you run it from fish and `SHELL` names another shell. It also writes to `$XDG_CONFIG_HOME/fish/config.fish` when `XDG_CONFIG_HOME` is set [#19401](https://github.com/pnpm/pnpm/issues/19401).

- `pnpm setup` now updates the `env.nu` file that Nushell loads. It respects `XDG_CONFIG_HOME`, and on macOS it defaults to `~/Library/Application Support/nushell/env.nu` [#19399](https://github.com/pnpm/pnpm/issues/19399).

- Packages whose build scripts are not approved yet are now hard linked from the store like other packages. pnpm previously copied or cloned their files on every install. A build that is approved later still runs on private copies of the files.

- `pnpm install` no longer hashes the uncompressed tar of a package whose `.tgz` the lockfile pins. After a project switches to `lockfile.integrityTarget: tar`, `pnpm install` may download packages again to learn their hashes, even if the store holds them.

- The install summary no longer reports optional dependencies for other platforms as removed. `pnpm add`, `pnpm update`, and `pnpm remove` listed and counted them although they were never installed.

- Fixed `pnpm install` changing the locked version of an auto-installed peer when another workspace project added or removed an unrelated dependency [#19382](https://github.com/pnpm/pnpm/issues/19382).

- Shims published or refreshed by pnpm in WebContainers now use the Node.js executable that launched pnpm.

- With `gitBranchLockfile` enabled, `pnpm store status` now detects modified packages that are listed only in the current branch's lockfile [#19370](https://github.com/pnpm/pnpm/pull/19370).

- `pnpm install` and `syncInjectedDepsAfterScripts` no longer delete source files from a workspace package. This happened with `nodeLinker: hoisted` when a project depended on an injected workspace package both directly and through another injected package [#19471](https://github.com/pnpm/pnpm/pull/19471).

- `pnpm update --depth <n>` no longer updates an `npm:` dependency below the depth limit when the same dependency also occurs within the limit.

- With `minimumReleaseAgeIgnoreMissingTime: false`, pnpm now checks each version's publication time even when the package's last modification date is older than the cutoff.

- A `!` entry in `minimumReleaseAgeExclude`, `trustPolicyExclude`, or `sideEffectsCache.exclude` now takes a package out of the names and patterns in the same list. Previously, `['myorg-*', '!myorg-risky']` exempted every package, `myorg-risky` included. A negated scoped name such as `!@myorg/risky` is accepted, and a negated entry with versions is an error.
