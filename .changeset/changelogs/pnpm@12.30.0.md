## 12.30.0

### Minor Changes

- Added `pnpm add --save-tool`. It adds a `crate:`, `aqua:`, or `gh-release:` package to `devDependencies` as a tool, such as `pnpm add --save-tool crate:cargo-nextest`. A crate added this way does not need `cargo.enabled`. `pnpm add` also sets `dependenciesMeta.<name>.tool` to `true` on the tools it adds.

- Approving the build of a package that ships a `binding.gyp` now adds an optional `node` peer dependency for that package to `packageExtensions`, if the projects of the workspace use different Node.js versions. Each project then builds its own copy of the package with its own Node.js. `pnpm add node@runtime:<version>` adds the entry for every such approved build if the project gets another Node.js. Remove the entry if the package's build does not depend on the Node.js version.

- `pnpm audit --fix=update` now writes a changeset when `update.changeset` is `true`, with the same rules as `pnpm update --changeset`.

- An override with a wildcard target, such as `"parent>@scope/*"`, can now use a `catalog:` value. Each matching dependency gets the version from its own catalog entry [#18572](https://github.com/orgs/pnpm/discussions/18572).

- `skills.dirs` can now be set in the global `config.yaml`, with `PNPM_CONFIG_SKILLS_DIRS`, or with `--config.skills.dirs`. Set it to `[]` to turn agent skills off on your machine, so installs stop listing skills that await approval [#18863](https://github.com/pnpm/pnpm/discussions/18863).

  `pnpm approve` now saves the chosen agent skill directories in the global `config.yaml`. A project's `pnpm-workspace.yaml` may only set `skills.dirs: []`, which turns agent skills off for the project. pnpm ignores a non-empty list there and prints a warning.

- An npm package in `devDependencies` can be installed as a tool by setting `dependenciesMeta.<name>.tool` to `true`, or with `pnpm add --save-tool <name>`. pnpm links only the tool's commands into `node_modules/.bin`, so the project's code cannot import it, and hoists nothing the tool depends on. Unless `frozenStore` or `symlink: false` is set, the tool and its dependencies are installed into the global virtual store, so projects that use the same tool share one copy. The hoisted linker installs a tool like any other dependency [#18923](https://github.com/pnpm/pnpm/pull/18923).

- `pnpm outdated -r` lists the projects that use a package only if they declare it with different specifiers, have it at different versions, or some of them are already up to date. A package that every project declares the same way, such as through a catalog, no longer fills the `Dependents` column with every project name. The table and list no longer split a package's row by dependency type [#18900](https://github.com/orgs/pnpm/discussions/18900).

- `pnpm permissions approve` and `pnpm permissions list` accept `--capability=build` or `--capability=skills` to decide or list only that capability. With `--capability`, a package that has no pending request is approved or denied without a prompt, so it works in CI.

  `pnpm permissions list` accepts `--status=granted`, `--status=denied`, or `--status=pending`, comma-separated, to list only those sections.

  `pnpm approve-builds` is now an alias of `pnpm permissions approve --capability=build`, and `pnpm ignored-builds` is an alias of `pnpm permissions list --capability=build --status=denied,pending`. `pnpm ignored-builds` now prints its two groups as the "Denied" and "Awaiting approval" sections of `pnpm permissions list`.

  `pnpm permissions approve` now rejects a bare package name that cannot identify a pending `file:`, `link:`, or tarball dependency, as `pnpm approve-builds` already did. A bare name can still deny a Git dependency.

- When a download from `https://github.com/<owner>/<repository>/releases/download/` still fails with a server error, `408`, or `429` after the retries, `pnpm install` now downloads the file through GitHub's API and checks it against the checksum in `pnpm-lock.yaml`. This covers `gh-release:` and `aqua:` tools, and runtimes released on GitHub such as Bun and Deno [#18884](https://github.com/pnpm/pnpm/discussions/18884).

- A runtime that a project depends on, such as `node@runtime:24`, is installed like a tool. pnpm links only its commands into `node_modules/.bin`, so the project no longer gets a `node_modules/node` directory. The hoisted linker still installs it at `node_modules/node` [#18923](https://github.com/pnpm/pnpm/pull/18923).

- Added support for distributing security patches via `configDependencies` using static configuration in `pnpm-workspace.yaml`:

  - Allowed `patchedDependencies` to be loaded from `configDependencies` via `include` with package-confined patch paths. `allowUnusedPatches` can also be loaded from `configDependencies` via `include`.
  - Added `patchedDependencies.unused` (`error`, `warn`, or `ignore`) and per-patch `unused` policy overrides.
  - Added `fixes` (list of GHSA advisory IDs) on detailed `patchedDependencies` entries. `pnpm audit` suppresses matching advisories when `pnpm-lock.yaml` records the patch.

- Added the `skills.gitignore` setting. When it is `false`, pnpm does not list skill links in the `.gitignore` of a project's agent skill directories [#18908](https://github.com/orgs/pnpm/discussions/18908).

- `crate:`, `aqua:`, and `gh-release:` tools are installed like npm tools. pnpm links only their commands into `node_modules/.bin`, so a project no longer gets a `node_modules/<name>` directory for a tool. Unless `frozenStore` or `symlink: false` is set, pnpm places them in the global virtual store. The hoisted linker still installs them at `node_modules/<name>` [#18923](https://github.com/pnpm/pnpm/pull/18923).

### Patch Changes

- pnpm no longer treats a range that admits a `0.0.0` prerelease, such as `* 0.0.0-0`, as covered by `*` or `>=0.0.0`. This affects how overrides with version ranges are ranked by specificity and which audit patch ranges count as covered [#18966](https://github.com/pnpm/pnpm/issues/18966).

- pnpm now treats `x`, `X`, `>=0.0.0`, and the other spellings that npm reads as `*` the same as `*`. A dependency or peer dependency with such a range resolves and checks the lockfile the way a `*` range does [#18942](https://github.com/pnpm/pnpm/issues/18942).

- `pnpm audit --fix=update` no longer runs an update when no advisory is selected for fixing. Previously it could still rewrite dependency ranges in `package.json`.

- `pnpm audit --fix=override` now updates an existing override that still pins a vulnerable package to a vulnerable version. Before, that override could outrank the added one, so the vulnerability stayed after `pnpm install` [#18877](https://github.com/pnpm/pnpm/issues/18877).

- Fixed `pnpm audit` reporting no patched version for advisories with a hyphen vulnerable range such as `1.0.0 - 2.0.0`. `pnpm audit --fix` now fixes those advisories. If an advisory lists several vulnerable ranges, the patched version is now above all of them.

- Sped up multi-entry updates to `pnpm-workspace.yaml` during `pnpm approve-builds`, `pnpm install`, `pnpm add --config`, and catalog migrations. Updating `allowBuilds`, `permissions`, `catalogs`, `configDependencies`, `overrides`, and `patchedDependencies` now scans and edits the manifest in one batch instead of once per entry [pnpm/tasks#334](https://github.com/pnpm/tasks/issues/334).

- Long-lived processes that resolve npm dependencies now bound the in-memory semver range cache instead of retaining every distinct range string indefinitely.

- pnpm now keeps a Bun release's checksum list in the pnpm cache directory. Resolving a Bun version again, for example with `pnpm runtime set bun <version>` or a `bun@runtime:<version>` dependency, no longer downloads the list. pnpm also retries a failed download of the list.

- The pipeline report's `changedProjects` count no longer includes an extra project for a changed file that is outside every workspace project [#19021](https://github.com/pnpm/pnpm/issues/19021).

- Fixed `pnpm -r run` and `pnpm -r exec` hanging in a terminal when scripts that run concurrently read standard input. These scripts now get an empty pipe as standard input, not the terminal [#18892](https://github.com/pnpm/pnpm/issues/18892).

- If a setting is set as both `pnpm_config_<key>` and `PNPM_CONFIG_<KEY>`, pnpm now uses the variable that comes later in the environment, as npm does. The pnpm installer reads `npm_config_*` and `PNPM_CONFIG_*` variables the same way. An empty variable in one spelling no longer hides a value set in the other, except for settings where an empty value has a meaning [#19002](https://github.com/pnpm/pnpm/issues/19002).

- `pnpm dist-tag add` now fails with `ERR_PNPM_DIST_TAG_ADD_INVALID_VERSION` when the version is not strict semver, such as `1.0.0beta` or `01.0.0`. pnpm sent such a version to the registry as written [#18820](https://github.com/pnpm/pnpm/pull/18820).

- dlx no longer reuses a cached install when the `supportedArchitectures` axes name the same platforms in a different order.

- `pnpm dlx` now reuses a cached install only when the pnpmfiles the install runs are unchanged. Before, editing a global or configured pnpmfile kept serving the install cached before the edit.

- A change intent file named with a doubled extension, such as `foo.md.md`, no longer overrides the bumps of `foo.md` in the release plan. Each file now keeps its own ID [#18995](https://github.com/pnpm/pnpm/issues/18995).

- pnpm now links bins whose shebang names the interpreter right after `env -S` with no space in between [#19026](https://github.com/pnpm/pnpm/issues/19026).

- Sped up package metadata cache lookups and writes during dependency resolution.

- Sped up release plan assembly for `pnpm version -r` and `pnpm change status` in workspaces with many packages and change intents [pnpm/tasks#340](https://github.com/pnpm/tasks/issues/340).

- Sped up uncached lockfile verification during `pnpm install` when no supply-chain policy such as `minimumReleaseAge` or `trustPolicy` applies to registry packages [pnpm/tasks#330](https://github.com/pnpm/tasks/issues/330).

- `pnpm fetch` no longer fails when the lockfile has an injected workspace package or a local directory dependency whose source is not present. It skips these packages and still fetches their dependencies.

- A `--filter` selector that selects both the dependents and the dependencies of a project, such as `...foo...`, no longer selects the dependencies of projects that only an earlier selector picked [#18960](https://github.com/pnpm/pnpm/issues/18960).

- `pnpm install` now fails when it cannot resolve an optional dependency that a project or a local directory dependency declares. It used to leave the dependency out and report it with an info line. An optional dependency of a package from a registry is still left out when it cannot be resolved.

  `pnpm install --frozen-lockfile` now fails with `ERR_PNPM_OUTDATED_LOCKFILE` when `package.json` declares an optional dependency that `pnpm-lock.yaml` has no entry for. A lockfile written with `supportedArchitectures.resolve` may still leave out optional dependencies [#18902](https://github.com/pnpm/pnpm/issues/18902).

- Fixed frozen installs using a stale workspace link in a snapshot after merging branch lockfiles. A package snapshot that pointed at the dependency's old publish directory now points at the reconciled one.

- Fixed frozen installs using a stale workspace link after merging branch lockfiles. A project the merge added kept pointing at the dependency's old publish directory instead of the reconciled one.

- The pnpm installer now accepts a package if any of its npm registry signatures from a trusted, unexpired key verifies. Before, it checked only the first such signature, so a package signed during an npm key rotation could fail with "expired" or "is not valid" [#18941](https://github.com/pnpm/pnpm/issues/18941).

- When the pnpm package downloads its native binary on first run, the wrapper now reads the global `config.yaml` and `auth.ini` from `PNPM_CONFIG_HOME` when it is non-empty.

- The pnpm installer now reports "could not be found" for a requested version such as `toString` or `constructor`. Before, it treated these names as found and then crashed [#18985](https://github.com/pnpm/pnpm/issues/18985).

- pnpm can now download its executable from an Azure Artifacts feed that has not yet cached the executable's package from its upstream. The download no longer sends `sec-fetch-*` request headers, which made Azure Artifacts answer with a 400 [#18949](https://github.com/pnpm/pnpm/issues/18949).

- The installer now reads `HTTPS_PROXY`, `HTTP_PROXY`, `PROXY`, and `NO_PROXY` before their lowercase spellings, as `pnpm` does. An empty `https_proxy` no longer hides a proxy set in `HTTPS_PROXY` [#18984](https://github.com/pnpm/pnpm/issues/18984).

- A git-hosted dependency that is built on install, such as one with a `prepare` script, now keeps its `bundleDependencies`. `pnpm pack` of a git repository now packs them too.

- The notice that `pnpm add -g` and `pnpm update -g` print for packages awaiting approval now names `pnpm approve -g`. It named `pnpm approve`, which reviews the project in the current directory.

- `pnpm update` no longer warns that a package was held back, and no longer suggests an override, when the version it updates to is newer than the version the warning would recommend [#19023](https://github.com/pnpm/pnpm/issues/19023).

- The hint in the `minimumReleaseAge` errors for Cargo crates now names the crate to add to `minimumReleaseAgeExclude`. The hint in the `pnpm edit` error for a package missing from the installed lockfile now names the package. Both hints printed a literal `{name}` or `{part}` placeholder before [#18872](https://github.com/pnpm/pnpm/pull/18872).

- With `nodeLinker: hoisted`, a package no longer gets a nested copy of a peer that a dependency takes under an alias. For example, `typescript@7` installed as `@typescript/native` no longer shadows the project's `typescript@6` [#18971](https://github.com/pnpm/pnpm/issues/18971).

- Messages that `readPackage` and `afterAllResolved` hooks write with `context.log()` are now reported when more than one pnpmfile is loaded, such as a global pnpmfile beside the project's. Each message names the pnpmfile that wrote it [#19003](https://github.com/pnpm/pnpm/issues/19003).

- A hyphen range followed by build metadata, such as `1.2.3 - 2.3.4 +build`, is now a valid version range, as it is in npm [#18968](https://github.com/pnpm/pnpm/issues/18968).

- `update.ignoreDeps` now applies to GitHub Actions checked by `pnpm outdated` and `pnpm update` with `--include-github-actions` or `update.githubActions`. A pattern such as `actions/checkout` or `actions/*` holds the matching actions at their current versions [#18921](https://github.com/pnpm/pnpm/issues/18921).

- Engine, peer dependency, and lockfile range checks now read ranges the way npm's `semver` does. A range npm rejects, such as `* || latest`, no longer matches every version, and spellings npm accepts, such as `==*` and `1.2+build`, now match [#18943](https://github.com/pnpm/pnpm/issues/18943).

- `pnpm version -r` now lists a change intent's summary under the highest bump the intent declares for a package, when the intent references that package both by name and by directory. Before, the changelog used whichever reference came first, so the summary could land under a lower heading or be dropped [#18956](https://github.com/pnpm/pnpm/issues/18956).

- Removing a setting, catalog entry, or override from `pnpm-workspace.yaml` no longer changes the value of a multi-line setting written above it. Removing the last catalog entry or override no longer leaves the file ending in a blank line.

- `pnpm version` now fails with `ERR_PNPM_VERSIONING_PRERELEASE_OVERFLOW` when a package on a lane already has the largest prerelease number a version can hold. It no longer releases at a lower prerelease version [#18957](https://github.com/pnpm/pnpm/issues/18957).

- `pnpm version` now quotes a project directory or intent id named `Null`, `NULL`, `True`, `TRUE`, `False`, or `FALSE` when it writes `.changeset/ledger.yaml`. Before, a name such as `Null` or `NULL` was written unquoted and the next command failed to read the ledger [#18994](https://github.com/pnpm/pnpm/issues/18994).

- `pnpm list --dev` and `pnpm why --dev` no longer show the project's own `optionalDependencies`, even with `--optional`. They still show the optional dependencies of dev dependencies.

- Hashing the lockfile for the lockfile verification cache uses less memory and about a third less CPU time on large lockfiles [#19061](https://github.com/pnpm/pnpm/issues/19061).

- Merging branch lockfiles under `mergeGitBranchLockfiles` uses less memory and CPU time on large lockfiles.

- pnpm no longer caches a Python release list that has no checksums, such as a mirror's maintenance page. Before, pnpm reused that page for up to 24 hours when it looked for a Python interpreter to install [#19010](https://github.com/pnpm/pnpm/issues/19010).

- `pnpm publish --new-version` now checks every `publishConfig.directory` before it writes any `package.json`. A directory outside the package, or outside the workspace in a workspace, fails with `ERR_PNPM_INVALID_PUBLISH_DIRECTORY` and leaves every manifest unchanged [#18997](https://github.com/pnpm/pnpm/issues/18997).

- pnpm now rejects a lockfile in the experimental next format when a project dependency or a catalog entry is written as a range or a dist-tag without a version. It reports that the version does not follow from the specifier [#19020](https://github.com/pnpm/pnpm/issues/19020).

- `noproxy` and `NO_PROXY` entries now match hostnames regardless of letter case, so an entry such as `REGISTRY.EXAMPLE.COM` bypasses the proxy for `registry.example.com` [#19009](https://github.com/pnpm/pnpm/issues/19009).

- pnpm now retries a failed download of a Node.js release's checksum list and its signature, following the `fetchRetries` settings. A single timeout or server error from the Node.js mirror no longer fails the install [#18937](https://github.com/pnpm/pnpm/issues/18937).

- pnpm no longer reads a specifier that starts with `npm:` or another resolver's protocol as a local path. Such a specifier with `/` in it could resolve to a local directory. It now always fails with `ERR_PNPM_UNSUPPORTED_PROTOCOL` [#18959](https://github.com/pnpm/pnpm/issues/18959).

- `pnpm config` and `pnpm pkg get` now look up a numeric segment of a property path under the key JavaScript gives that number, such as `1e+21` for `[1000000000000000000000]` and `1.5` for `[1.5]` [#18872](https://github.com/pnpm/pnpm/pull/18872).

- `pnpm deploy --offline` no longer fails with `ERR_PNPM_NO_OFFLINE_META` when the lockfile binds an optional peer to a package from elsewhere in the dependency graph. pnpm now reads that peer from the store, as it does for the rest of the locked graph [#18832](https://github.com/pnpm/pnpm/issues/18832).

- `pnpm install` now warns when several overrides with different values match the same dependency and none of them is more specific than the others. The warning names the override pnpm applied, which is the first one in `overrides`. The overrides that lost are no longer reported as matching no dependency [#18876](https://github.com/pnpm/pnpm/issues/18876).

- `pnpm pack` and `pnpm publish` no longer fail with `ENOENT` on Linux when the package contains a file whose name is not valid UTF-8. If two such names differ only in their invalid bytes, pnpm now reports an error naming both files [#19011](https://github.com/pnpm/pnpm/issues/19011).

- pnpm now reads `package.yaml` with YAML 1.2 rules, so only `true` and `false` are booleans. A dependency named `n`, `yes`, `off`, or another YAML 1.1 boolean word keeps its name when pnpm reads or rewrites the manifest. Previously it was read as `"true"` or `"false"` [#18964](https://github.com/pnpm/pnpm/issues/18964).

  Like npm, pnpm now treats any truthy `private` value, such as `"yes"`, as private. `pnpm publish` refuses such a package, and recursive publishing and release planning skip it.

- Sped up postinstall build caching by hashing and writing built package files to the store in parallel.

- pnpm no longer crashes when a patch file has a hunk header with an oversized line number [#18963](https://github.com/pnpm/pnpm/issues/18963).

- A `patchedDependencies` key written with a leading `v`, such as `foo@v1.2.3`, now applies the patch to `foo@1.2.3`. Two keys for the same version, such as `foo@1.2.3` and `foo@v1.2.3`, now fail with `ERR_PNPM_PATCH_DUPLICATE_VERSION` [#18970](https://github.com/pnpm/pnpm/issues/18970).

- A patch file in plain unified diff format now fails to apply if a `---` or `+++` path is absolute or has `..` as its first component. Before, pnpm dropped that first component and patched a file inside the package [#18962](https://github.com/pnpm/pnpm/issues/18962).

- A `!value` entry in a package's `os`, `cpu`, or `libc` field now excludes that platform even when the same list also names it, as in `"os": ["linux", "!linux"]`. Such a package was installed on the platform it excludes [#18952](https://github.com/pnpm/pnpm/issues/18952).

- A dependency pinned to an exact version with build metadata, such as `1.0.0+build`, now makes pnpm prefer `1.0.0` when it resolves other ranges of the same package [#19022](https://github.com/pnpm/pnpm/issues/19022).

- Durations in the output, such as "Done in 59.9s", no longer round up to an invalid "60s" or "59m 60s". Seconds are now floored to one decimal [#19004](https://github.com/pnpm/pnpm/issues/19004).

- `pnpm store prune` now removes the pnpm versions and other package managers that projects pinned but no pnpm ran since the previous prune. They are downloaded again the next time a project uses them [#19173](https://github.com/pnpm/pnpm/issues/19173).

- PowerShell command shims now keep `$`, backticks, and double quotes in a bin path, an interpreter path, or a `NODE_PATH` entry as literal text [#18999](https://github.com/pnpm/pnpm/issues/18999).

- Outside a workspace, `pnpm install` no longer looks for a Python interpreter in the project's own directories on PATH, such as `node_modules/.bin`, or in relative PATH entries [#18998](https://github.com/pnpm/pnpm/issues/18998).

- Installing Python wheels no longer reads every wheel file a second time to hash it for the installed `RECORD`. pnpm records the digest the store already computed for each unmodified file [#19055](https://github.com/pnpm/pnpm/issues/19055).

- Installs with a `readPackage` hook spend less time in the hook worker. pnpm now validates each returned manifest while serializing it, so it no longer parses the manifest back and validates it a second time [#19052](https://github.com/pnpm/pnpm/issues/19052).

- `pnpm rebuild` now works in a `pnpm deploy` target that was copied away from its workspace. A workspace package that the deploy installed as a `file:` dependency is rebuilt from its deployed copy when its source directory no longer exists [#18951](https://github.com/pnpm/pnpm/issues/18951).

- An error about a runtime's checksum list no longer shows the credentials or the query string of the tool mirror URL.

- The Docker images are now built on the current Debian and Alpine base images [#18933](https://github.com/pnpm/pnpm/issues/18933).

- The switch to the pnpm version pinned by `packageManager` and the pnpm installer now retry a registry response whose body was cut short or does not parse as JSON. Before, one truncated response failed the run with `ERR_PNPM_PNPM_ENGINE_IDENTITY_UNVERIFIABLE` or a JSON parse error [#18631](https://github.com/orgs/pnpm/discussions/18631).

- `verifyDepsBeforeRun` no longer requires a workspace dependency to be installed when the selected project holds an injected copy of it. It still requires the projects that copy links, and the projects linked through a bare path dependency such as `"b": "../b"`.

- pnpm no longer hoists a runtime that a package takes as a peer dependency. A hoisted runtime put its `node` command on the `PATH` of the build scripts of every other dependency.

- With `dedupePeers` enabled, the lockfile no longer repeats the package name when it records a Node.js runtime or a git dependency as a peer. A runtime is recorded as `node@runtime:<version>`. It was recorded as `node@node@runtime:<version>`. A git dependency reused from the lockfile is now recorded the same way as a freshly resolved one.

- `pnpm install --os`, `--cpu`, and `--libc` now install the runtime archive of the selected platform when the project uses the global virtual store [#18918](https://github.com/pnpm/pnpm/pull/18918).

- Runtimes, such as a `node@runtime:` dependency, are installed into the global virtual store again when a project uses its own virtual store. Projects that pin the same runtime share one copy, and pnpm removes the copy an earlier install left in `node_modules/.pnpm` [#18918](https://github.com/pnpm/pnpm/pull/18918).

- Fixed tarball and metadata requests failing with a 401 from a registry that redirects to another path on the same host. pnpm now keeps the `Authorization` header on an HTTPS redirect that stays on the same origin [#18888](https://github.com/pnpm/pnpm/issues/18888).

- `pnpm sbom --split` in a workspace with a lockfile per project now reads each project's dependencies from that project's own install, including a project whose `packageConfigs` entry sets its own `modulesDir`. Before, a `file:` dependency such as `file:../lib` could be reported with the license and other metadata of another project's `lib`.

- `pnpm sbom` now reports the license of a dependency that declares it in the legacy `licenses` array or as a `license` object, as `pnpm licenses` does [#19103](https://github.com/pnpm/pnpm/issues/19103).

- `pnpm sbom` now reports the license of a linked workspace project that declares it in the legacy `licenses` array or as a `license` object. A dependency or linked workspace project whose `license` is an empty string no longer gets an empty license name in the SBOM [#19103](https://github.com/pnpm/pnpm/issues/19103).

- `pnpm sbom --sbom-format spdx` now writes a license that is not an SPDX identifier or expression, such as `UNLICENSED`, as a `LicenseRef-` identifier. The document lists each one in `hasExtractedLicensingInfos` with the original text. Before, the SBOM put the raw text in `licenseDeclared` and `licenseConcluded`, which strict SPDX validators reject. Each `LicenseRef-` that a license expression names is now listed there too, so every reference in the document is declared. If several packages name the same `LicenseRef-`, each package gets its own. An SPDX identifier in a different case, such as `mit`, is now written in its canonical form.

- When a `package.json` script replaces a built-in command such as `pnpm deploy` or `pnpm rebuild`, the script now receives the options typed after the command name, such as `--dry-run` [#18827](https://github.com/pnpm/pnpm/issues/18827).

- pnpm now accepts versions and ranges whose numbers go up to JavaScript's `Number.MAX_SAFE_INTEGER` (`9007199254740991`), as npm does. Numbers above `900719925474099` were rejected [#18967](https://github.com/pnpm/pnpm/issues/18967).

- `pnpm version -r` now keeps an intent file shared by packages released in separate runs until each earlier release's published notes or `CHANGELOG.md` contain its entry. Before, a published version without that entry let pnpm delete the file and lose the entry. For a package that publishes its notes to a separate registry, pnpm now checks that registry.

- With `shellEmulator: true`, a glob that starts with a literal dot, such as `.env*` or `apps/*/.env*`, matches dotfiles again. Before, the script received the pattern unexpanded, and `.*` expanded to `..` and an empty argument [#18896](https://github.com/pnpm/pnpm/issues/18896).

- When a signal such as `SIGTERM` reaches pnpm outside a terminal, as it does in a container, pnpm now waits for the script it runs to finish shutting down, however long that takes. The wait covers the processes the script started that stay in its process group. A container's grace period applies to the script again when pnpm runs as PID 1. A process that ignores the signal keeps pnpm waiting until a third signal or `SIGKILL` arrives [#18874](https://github.com/pnpm/pnpm/issues/18874).

- Omit unused `patchedDependencies` loaded from `configDependencies` from `pnpm-lock.yaml` and skip hashing them during lockfile freshness checks.

- `pnpm install` and `pnpm fetch` now bound the store-index write queue, reducing peak memory usage during large cold installs and store prefetches.

- The experimental store loader no longer hashes every store file it loads. It verifies the hash only of a store file modified after `pnpm install` wrote the store manifest, as `verifyStoreIntegrity` does during installation [#19054](https://github.com/pnpm/pnpm/issues/19054).

- `patchedDependencies` keys now read their version range the way npm's `semver` does. pnpm rejects a key whose range npm rejects, such as `pkg@x.1.0` or `pkg@01.02.03`, with `ERR_PNPM_PATCH_NON_SEMVER_RANGE`. Ranges such as `pkg@1.2+build` are now accepted, and `pkg@1.2.3-alpha <1` no longer patches `0.0.0` [#18969](https://github.com/pnpm/pnpm/issues/18969).

- `pnpm audit` and override selectors now treat a version range that npm's `semver` rejects, such as `01.02.03` or `|| 01.02.03`, as invalid. Such a range no longer counts as covering another range [#18944](https://github.com/pnpm/pnpm/issues/18944).

- On Windows, `@pnpm/napi` calls no longer hang after a `Ctrl+C` that the Node.js process survives, such as one handled by a `SIGINT` listener. Writes of the lockfile and other files then finish or fail.

- Resolving a `gh-release:` or `aqua:` tool now fails if its `.tar.xz` release archive has a damaged end. pnpm no longer locks an archive that it cannot install [#19008](https://github.com/pnpm/pnpm/issues/19008).

- `pnpm update --changeset` now reports an invalid `.changeset/config.json` or an unsafe `.changeset` directory before it updates any dependency. Previously the error came after the update, and the changeset for that update was lost.

- `pnpm install` now also upgrades a locked direct dependency when the raised peer requirement comes from a dependency of a new or changed dependency. pnpm already did this when the new or changed dependency declared the peer itself [#18680](https://github.com/pnpm/pnpm/issues/18680).

- With `lockfile.format` set to `v13`, `pnpm-lock.yaml` records tools such as Node.js with `tool:`, as in `node@tool:22.0.0`. The `v9` format still records them with `runtime:` [#19025](https://github.com/pnpm/pnpm/issues/19025).

- Reading and writing lockfiles under `lockfile.format: v13` uses less memory and CPU time when packages form deep peer chains or dependency cycles.

- `pnpm version` and the other versioning commands now reject a lane name in `versioning.lanes` that is empty, purely numeric, or contains characters other than alphanumerics and hyphens. Such names produced invalid prerelease versions [#18955](https://github.com/pnpm/pnpm/issues/18955).

- `pnpm version from-git` now fails with `ERR_PNPM_INVALID_VERSION_FROM_GIT` on a tag that is not a valid version. A tag like `v1.2.0beta`, `v01.2.0` or `v1.2.0-01` was read loosely and wrote a version the tag doesn't hold, such as `1.2.0-beta`.

- Exact versions in `minimumReleaseAgeExclude`, `trustPolicyExclude`, and the other package-and-version settings are now validated like npm's `semver.valid`. A loose spelling such as `foo@01.2.3` or `foo@1.2.3alpha` is now reported as an invalid version. Previously, pnpm silently rewrote it to a different version [#18958](https://github.com/pnpm/pnpm/issues/18958).

- `pnpm version` now fails with `ERR_PNPM_INVALID_VERSION` when the `version` field in `package.json` is not a valid version. A version like `1.2.0beta`, `01.2.0` or `1.2.0-01` was read loosely and bumped to a version it doesn't hold, such as `1.2.0`.

- Sped up dependency resolution when package metadata is already in the cache [pnpm/tasks#328](https://github.com/pnpm/tasks/issues/328).

- The `@pnpm/wasm` build of pnpm now closes files that a command opened in descriptors 0, 1, or 2 when the command exits. It no longer closes an inherited standard stream that the command moved to a higher descriptor [#18987](https://github.com/pnpm/pnpm/issues/18987).

- The `@pnpm/wasm` build of pnpm no longer aborts when a host resource fails to close. The failure is reported as a close error [#18990](https://github.com/pnpm/pnpm/issues/18990).

- In StackBlitz WebContainers, a response without a body, such as one to a `HEAD` request or a `204`, now keeps its `Content-Length` and `Content-Encoding` headers [#18991](https://github.com/pnpm/pnpm/issues/18991).

- Sped up `@pnpm/wasm` host operations during filesystem path checks, streamed HTTP downloads, and host RPC responses [pnpm/tasks#348](https://github.com/pnpm/tasks/issues/348).

- Scripts that run longer than the `TMOUT` environment variable are no longer killed with `SIGKILL` after `TMOUT` seconds [#19149](https://github.com/pnpm/pnpm/issues/19149).

- Running `pnpm why` inside a workspace package now searches only that package, as `pnpm list` does. It no longer reports dependencies that only a sibling package uses. Pass `--recursive` to search the whole workspace.

- Recursive commands no longer run a workspace project before a dependency of it when the two projects are in different dependency cycles. pnpm now ignores only the dependencies inside a cycle when it orders projects [#18954](https://github.com/pnpm/pnpm/issues/18954).

- Sped up edits to `package.yaml` and nested `pnpm-workspace.yaml` settings in `pnpm config set`, `pnpm add`, and related commands [pnpm/tasks#342](https://github.com/pnpm/tasks/issues/342).

- Writing a `package.yaml` no longer adds spaces to strings that contain the Unicode line separator U+2028 or the paragraph separator U+2029 [#18965](https://github.com/pnpm/pnpm/issues/18965).

- pnpm now installs Yarn 6 on Linux musl hosts, such as Alpine, when the release ships only a musl build for the host's CPU [#19013](https://github.com/pnpm/pnpm/issues/19013).

- `pnpm import` no longer records a version pin for a `yarn.lock` entry whose key is a URL with an `@` in it, such as `git+ssh://git@github.com/org/repo.git` [#18953](https://github.com/pnpm/pnpm/issues/18953).

- pnpm now leaves the symbolic links of a zip archive out when it extracts a runtime or another archive that does not keep links, as it does for a tarball. It used to store each link as an executable file holding the link's target [#18993](https://github.com/pnpm/pnpm/issues/18993).

- Updated dependencies:
  - get-pnpm@0.2.0
