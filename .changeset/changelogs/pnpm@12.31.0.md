## 12.31.0

This release lets `pnpm fetch --filter` work from the lockfile alone, adds `pnpm permissions check`, removes unused patches and permissions automatically with `unused: prune`, and lowers the peak memory use of `pnpm install`. It carries security fixes, listed first under Patch Changes.

### Minor Changes

- `pnpm fetch --filter` and `--filter-prod` now resolve path and graph selectors such as `{packages/app}...` from `pnpm-lock.yaml` when the workspace uses a shared lockfile. A filtered fetch no longer needs the projects' `package.json` files on disk, so a Docker build can fetch dependencies after copying only the lockfile [#16441](https://github.com/orgs/pnpm/discussions/16441).

- Added `pnpm permissions check`. It fails when installed dependencies have permissions awaiting approval, so CI can catch new permission requests [#19144](https://github.com/orgs/pnpm/discussions/19144).

- `patchedDependencies.unused` accepts a new value, `prune`. When a patch matches no installed package, pnpm removes its `patchedDependencies` entry and deletes its patch file. `pnpm update` can now move a dependency past a patched version without failing with `ERR_PNPM_UNUSED_PATCH`.

- `permissions.unused` accepts `prune` too. With `permissions: {unused: prune, rules: {}}`, `pnpm install`, `pnpm add`, `pnpm update`, `pnpm remove`, and `pnpm dedupe` drop the `permissions` and `allowBuilds` entries from `pnpm-workspace.yaml` whose package is no longer in the freshly written lockfile.

- `pnpm outdated --long` now shows how long ago the latest version of each package from an npm registry was published, in an `Age` column such as `3h` or `2d`. With `--json --long`, each entry's `latestManifest` gets a `publishedAt` timestamp [#15835](https://github.com/orgs/pnpm/discussions/15835).

- `aqua:` tools whose registry entry sets `version_source: github_tag`, such as `aqua:golang/go`, now resolve from GitHub repository tags and git tag references. `minimumReleaseAgeIgnoreMissingTime` controls whether undated tool versions pass `minimumReleaseAge` or fail resolution with `ERR_PNPM_MISSING_TIME`.

- `gh-release:` and `aqua:` tools can now be read through a pnpr GitHub release mirror. Set `tools.github.mirror` in the global configuration. `pnpm-lock.yaml` keeps the github.com download URLs, so a lockfile works with and without the mirror.

- pnpm now prints a deprecation warning when a registry route inferred from `_auth` in the global `config.yaml` takes effect. The warning names the `registries` entry that preserves the route [pnpm/tasks#185](https://github.com/pnpm/tasks/issues/185).

### Patch Changes

#### Security

- The pnpm installer no longer sends the credentials in a registry URL such as `http://user:pass@registry.example.com/` to a plain-HTTP registry on another machine. It still sends them over HTTPS and to a loopback address [#19253](https://github.com/pnpm/pnpm/issues/19253).

- pnpm no longer copies a bin's shebang into the shims in `node_modules/.bin` if the shebang contains characters a shell would interpret, such as `$`, `;`, `&`, or quotes. Such a bin runs with the runtime its file extension implies, or is executed directly [#19247](https://github.com/pnpm/pnpm/issues/19247).

- `minimumReleaseAge` now applies to every version the registry dates, even when the registry's `time` field leaves out other versions of the package. Before, one undated version turned off the check for the whole package. pnpm skips the check only when it picks an undated version, and prints a warning when it does [#19295](https://github.com/pnpm/pnpm/issues/19295).

- A `minimumReleaseAge` that reaches back before the year -9999, such as `99999999999` minutes, now holds back every version. pnpm turned the age check off under such an age before, and installed versions published minutes earlier.

- Updated the embedded Node.js release keys to the current canonical `nodejs/release-keys` list.

#### Installing packages

- `pnpm install` now fails when a dependency such as `workspace:*` matches two workspace projects that have the same name and version. The error names the directories of both projects. Previously pnpm linked one of them without a warning [#19281](https://github.com/pnpm/pnpm/issues/19281).

- `pnpm install` and `pnpm add` no longer fail on package metadata that repeats a top-level key, such as the `modified` field that JFrog Artifactory sends twice. pnpm uses the last value [#19302](https://github.com/pnpm/pnpm/issues/19302).

- Installing a Deno runtime, for example with `pnpm runtime set deno latest -g`, no longer sends requests to GitHub's API. The installation could fail with `403 rate limit exceeded` on CI runners that share an IP address [#19326](https://github.com/pnpm/pnpm/issues/19326).

- A `file:` dependency on an uncompressed `.tar` archive now installs. Resolving it failed with `Failed to decode gzip: Corrupt data` [#19235](https://github.com/pnpm/pnpm/issues/19235).

- Fixed `pnpm deploy --offline` and `pnpm install --offline` failing with `ERR_PNPM_NO_OFFLINE_META` for a locked optional dependency that the current platform skips. pnpm now reads such a package from the lockfile when the store and the metadata cache do not have it [#19216](https://github.com/pnpm/pnpm/issues/19216).

- With the global virtual store, `pnpm install` no longer replaces the unchanged copy of an injected workspace package when the package has a build script that does not run, for example under `ignoreScripts: true`. Every install replaced the directory, which could break another process reading it [#19194](https://github.com/pnpm/pnpm/issues/19194).

- `pnpm install` once again creates the directories listed in `skills.dirs` in `pnpm-workspace.yaml` for approved skills. Your global `config.yaml` takes precedence. An empty list in either file turns agent skills off.

  pnpm now preserves unrelated dangling symlinks when linking skills.

- Reduced the peak memory use of `pnpm install`. pnpm now limits how much downloaded data waits in memory to be unpacked, and unpacks tarballs with smaller buffers. It keeps less registry metadata in memory after verifying the lockfile. On Linux and macOS, it also returns freed memory to the operating system sooner [#19330](https://github.com/pnpm/pnpm/issues/19330).

- Sped up installs that verify an existing lockfile. Hashing the pruned `time` section no longer builds a full JSON tree of the lockfile [pnpm/tasks#329](https://github.com/pnpm/tasks/issues/329).

#### Lockfile, frozen installs, and deploy

- `pnpm install --frozen-lockfile` no longer creates a missing `pnpm-lock.yaml` from the contents of `node_modules`. Previously the first run failed but wrote the file, so a second run passed [#19315](https://github.com/pnpm/pnpm/issues/19315).

- `pnpm install --frozen-lockfile --force` no longer fails on a missing or changed local tarball of an optional dependency for another platform, which it does not install. With `forceIgnoresPlatform`, pnpm installs that dependency and still checks its tarball.

- `pnpm install --dry-run` no longer recreates a missing `pnpm-lock.yaml` or updates the workspace state in `node_modules` after a previous install.

- `pnpm deploy --frozen-lockfile` now fails with `ERR_PNPM_OUTDATED_LOCKFILE` when the lockfile is not in sync with the `package.json` of the deployed project or of a workspace project deployed with it. It fails with `ERR_PNPM_NO_LOCKFILE` when the lockfile the projects need is missing. The `frozenLockfile` setting has the same effect. Previously the deploy ignored both and succeeded [#19214](https://github.com/pnpm/pnpm/issues/19214).

- `pnpm deploy --dry-run` now fails with `ERR_PNPM_DEPLOY_DRY_RUN` before it writes anything. Before, it ignored the flag and ran a full deploy [#19252](https://github.com/pnpm/pnpm/issues/19252).

#### Resolving and linking dependencies

- `pnpm install` now installs or reports a missing peer dependency of a package that is only reached through a dependency cycle. Such a peer was left out of `node_modules`, and `strictPeerDependencies` did not fail the install [#19314](https://github.com/pnpm/pnpm/issues/19314).

- Peer dependency diagnostics now read comparators such as `=1.2.3` and `>= 1.2.3` correctly when intersecting the ranges of a missing peer. pnpm reported such ranges as conflicts or narrowed them to a single version [#19245](https://github.com/pnpm/pnpm/issues/19245).

- A project that uses a stable version of a dependency no longer moves to a prerelease of the next major when `minimumReleaseAge` hides the stable version tagged `latest` and an older stable version is available. This applies to `pnpm update --latest`, `pnpm add <pkg>@latest`, and `pnpm outdated` [#19324](https://github.com/pnpm/pnpm/issues/19324).

- With `autoDedupe: true`, `pnpm install` now also deduplicates the dependencies of auto-installed peers [#19231](https://github.com/pnpm/pnpm/issues/19231).

- With `nodeLinker: hoisted`, a package no longer gets a nested copy of a peer when the project installs that peer under an alias. For example, `typescript` installed as `npm:@typescript/typescript6@6` is no longer shadowed by `typescript@7` installed as `@typescript/native` [#19266](https://github.com/pnpm/pnpm/issues/19266).

- `pnpm install` with `nodeLinker: hoisted` and `hoistingLimits` no longer installs a second copy of a peer dependency inside a package when the project already has the same copy next to it [#19328](https://github.com/pnpm/pnpm/issues/19328).

- A dependency declared as an `npm:` range without a package name, such as `"foo": "npm:^1.0.0"`, now reuses its locked version from the lockfile [#19242](https://github.com/pnpm/pnpm/issues/19242).

- A git dependency pinned to a commit hash written in uppercase now resolves to that commit [#19237](https://github.com/pnpm/pnpm/issues/19237).

- `aqua:` version ranges now match two-part release tags. For example, `26.x` matches `v26.1`. `pnpm outdated` now reports updates to tools with two-part versions.

#### Patches and workspace settings

- `pnpm rebuild` no longer applies a patch again to a dependency that is already patched. Each rebuild could insert the lines of some patches once more [#19318](https://github.com/pnpm/pnpm/issues/19318).

- `pnpm patch-remove` no longer fails when a patch it keeps has its file outside `patchesDir`.

- Delegating `patchedDependencies` to a config dependency in `include` now also lets it set `patchedDependencies.unused`. The policy applies only to that package's patches. Before, a config dependency such as `@pnpm/security-patches` failed with `ERR_PNPM_SETTING_NOT_DELEGATED` unless `patchedDependencies.unused` was listed too.

  Delegating `overrides` or `permissions` to a local file now also lets it set the `unused` policy nested in that setting.

- `pnpm-workspace.yaml` can now use a YAML boolean word such as `on`, `yes`, or `true` as a package key under `patchedDependencies.rules` or `permissions.rules`. pnpm failed to read such a file. Commands that edit the file also no longer fail when an `overrides` selector is such a word [#19240](https://github.com/pnpm/pnpm/issues/19240).

- `pnpm config set` now refuses a value the config file cannot hold, such as a plain value for the list setting `minimumReleaseAgeExclude`. The error shows the `--json` form to use. Before, pnpm wrote the value, and every later pnpm command failed to read the config file until the user edited it by hand.

#### Running scripts

- With `ignoreScripts: true`, `pnpm run <name>` and shortcuts such as `pnpm test` now skip the `pre<name>` and `post<name>` scripts, as npm does. The named script still runs [pnpm/pnpm.io#671](https://github.com/pnpm/pnpm.io/issues/671).

- `pnpm run` and `pnpm exec` no longer install dependencies first when only the registry of a scope has changed since the last install. The install ran when an `.npmrc` with a scoped registry was present for `pnpm install` and missing for later commands, as in a multi-stage Docker build [#19211](https://github.com/pnpm/pnpm/issues/19211).

- On Unix, a `SIGTERM` sent to the pnpm process now stops the script when `pnpm run` is a terminal's foreground job. pnpm passes the signal to the script and waits for it to exit. Previously the script kept running without a parent [#19198](https://github.com/pnpm/pnpm/issues/19198).

#### Packing and publishing

- `pnpm pack` and `pnpm publish` now write the same `repository` URL as `pnpm pkg fix`. A shorthand such as `owner/repo` or `github:owner/repo` becomes `git+https://github.com/owner/repo.git` in the packed `package.json` [#19339](https://github.com/pnpm/pnpm/issues/19339).

- `pnpm pack <tarball>` and tool installs from GitHub release archives now read every gzip member of a `.tgz`. A tar stream split across gzip members lost the files after the first member, or was rejected as unreadable [#19258](https://github.com/pnpm/pnpm/issues/19258).

- `pnpm pack` no longer includes the previous output tarball when it packs the same project again.

- `pnpm publish` now includes the current commit hash as `gitHead` in the registry version metadata without adding it to the tarball.

#### Inspecting and cleaning up projects

- `pnpm audit --fix=update` now also updates a package that only accepts vulnerable versions of its dependency, if a newer version within its declared range accepts a safe one [#19322](https://github.com/pnpm/pnpm/issues/19322).

- `pnpm audit --json` includes the `cvss` score and vector string of each advisory again [#19304](https://github.com/pnpm/pnpm/issues/19304).

- `pnpm sbom` no longer describes tools and runtimes as npm packages. A tool whose downloads are all files of one GitHub release has a `pkg:github` purl. A `crate:` tool has a `pkg:cargo` purl. Any other tool, such as Node.js, has a `pkg:generic` purl. The SBOM also lists the download of every platform that `pnpm-lock.yaml` records for a tool [#19341](https://github.com/pnpm/pnpm/issues/19341).

- `pnpm sbom` now uses only the author's name when `package.json` lists the author as `Name <email> (url)`. The CycloneDX author name and SPDX `supplier` previously included the email address and URL.

- `pnpm licenses list --dev` no longer includes the project's own `optionalDependencies`. It still checks optional dependencies of `devDependencies`.

- `pnpm list` and `pnpm why` now read `package.yaml` and `package.json5` manifests. Projects with these manifests were listed without a name and version, and `pnpm list --json` reported private ones as `"private": false`. The `--long`, `--find-by`, and `--ranges` options now read them in local directory dependencies too [#19334](https://github.com/pnpm/pnpm/issues/19334).

- `pnpm clean` and `pnpm purge` now work in a project with installed dependencies in WebContainers. They failed with a "Directory not empty" error.

- `pnpm clean` and `pnpm ci` now remove `node_modules/.pnpm-task-run-state-v1`, where recursive runs store the progress that `--resume-from` reads.

- When a command run with `--json` fails, `error.message` now names the file that is broken and the reason. Commands such as `pnpm list --json` and `pnpm audit --json` printed only the step that failed, such as "finding workspace projects" [#19306](https://github.com/pnpm/pnpm/issues/19306).

  `pnpm list` and `pnpm why` now report the `ERR_PNPM_BROKEN_LOCKFILE` error code when `pnpm-lock.yaml` cannot be parsed.

- When `pnpm store prune` cannot read what a registered project uses, such as a `pnpm-workspace.yaml` written for a newer pnpm, the error now names that project and suggests a fix [#19228](https://github.com/pnpm/pnpm/issues/19228).

#### Platforms and terminals

- On Windows, the first install of a `packageManager`-pinned pnpm no longer puts its `bin` directory on PATH as a `\\?\` path. Preparing a git-hosted dependency whose scripts call `pnpm` failed on that first run [#19271](https://github.com/pnpm/pnpm/issues/19271).

- On Windows, `pnpm run` no longer stays open after one Ctrl+C while `cmd` waits at its "Terminate batch job (Y/N)?" prompt. This happened when pnpm mistook an unrelated older process for a script that was still running.

- On Windows, warnings that name a workspace project by its directory no longer mix path separators. The unsupported engine warning showed `C:\ws\packages/tools` for a project listed by a multi-segment pattern such as `packages/tools`. It now shows `C:\ws\packages\tools`.

- The arrow keys now work in interactive prompts, such as `pnpm update --interactive`, when the terminal is in application cursor key mode. zsh can leave a terminal in this mode, for example in macOS Terminal and JetBrains IDEs [#19283](https://github.com/pnpm/pnpm/issues/19283).

- The published `pnpm`, `@pnpm/exe`, and `@pnpm/wasm` packages no longer include `dist/node_modules/.pnpm-workspace-state-v1.json`. Standalone release archives omit it too.
