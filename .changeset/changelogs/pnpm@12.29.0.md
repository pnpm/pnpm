## 12.29.0

This release lets `pnpm install --filter` install only selected dependencies, builds the executables of `crate:` development dependencies, and adds `rustup` as a tool dependency. Crates that pnpm builds now honor `minimumReleaseAge`.

### Minor Changes

- `pnpm install --filter` accepts a selector that names direct dependencies, such as `--filter ".>eslint"` or `--filter "app>:prod"`. pnpm then installs only those dependencies of the selected projects, from the lockfile. A CI job can install the tools it needs without installing every dependency.

- A `crate:<name>@<requirement>` entry of `devDependencies` now builds the executables of a crate and links them into `node_modules/.bin`. pnpm builds the crate with the `Cargo.lock` it is published with, and `pnpm-lock.yaml` records the checksum of the crate's archive, so an install from the lockfile builds the same crates, also with `--offline`. The build runs only when `allowBuilds` approves `crate:<name>` or `<name>@crate:<version>`, or when `dangerouslyAllowAllBuilds` is set.

- Added support for `rustup@tool:*` and `rustup@tool:<version>` in `devDependencies` (and `pnpm add -D rustup`). pnpm downloads rustup from the Rust distribution server, links it into `node_modules/.bin`, and sets `RUSTUP_HOME` to the shared `rustup/home` directory in the pnpm store when running scripts and `pnpm exec`, unless `RUSTUP_HOME` is already set.

- A direct dependency can now be marked optional with `dependenciesMeta.<name>.optional: true`, in any dependency group. pnpm skips such a dependency when it cannot be installed on the current platform, as it does an `optionalDependencies` entry. A project can now keep an `aqua:` or `gh-release:` tool in `devDependencies` and still install on a platform the tool has no download for.

- `aqua:` and `gh-release:` tools now install from `.tar.zst` release archives, including archives compressed with `zstd --long=27`. The WebAssembly distribution does not install them.

### Patch Changes

#### Installing packages

- pnpm no longer crashes on an empty `integrity`. `pnpm install` now fails with an error when a lockfile entry for a binary or a runtime has an empty `integrity`. pnpm also reports an error for a config dependency whose inline integrity is empty, and for a custom fetcher's binary resolution with an empty `integrity`. `pnpm audit signatures` now reports a package whose registry metadata has an empty `integrity` as invalid.

- An install that runs after an interrupted install no longer reports the project up to date. It relinks the dependencies the interrupted install changed to the versions in its lockfile [#18778](https://github.com/pnpm/pnpm/issues/18778).

- Sped up dependency resolution of packages that publish many versions. Among them are `react`, `react-dom`, `next`, `typescript`, `@types/node`, `tailwindcss`, `playwright`, `@typescript-eslint/parser`, `prisma`, and `@prisma/client`, each of which lists more than 2,000 versions.

- pnpm no longer adds group and other execute permissions to a package binary when the umask excludes them. Repeated installs under a private umask, such as `077`, now reuse the binaries they added to the store and no longer copy them.

- Project-local installs can hard-link unpatched dependencies whose build scripts are explicitly disabled in `allowBuilds`. Before, pnpm cloned or copied them on every install.

- `pnpm install` now caches the release records of access-gated packages from registries declared `serverType: pnpr`, so later installs do not fetch them again. An online install reuses such a record only after it has checked read access with the registry. An offline install reuses it without a check. Each record stays in the cache namespace of the caller that fetched it. pnpr now marks finished release records of access-gated packages `immutable` [pnpm/tasks#244](https://github.com/pnpm/tasks/issues/244).

#### Lockfile and frozen installs

- A project that starts using a `catalog:` entry now resolves it to the version the lockfile already records for that catalog entry, as long as the entry's range has not changed. Before, it could get a newer version that another package had locked in the entry's range, and `pnpm install --frozen-lockfile` then rejected the lockfile. A plain `pnpm install` now repairs a lockfile in which projects disagree on a catalog entry's version [#18764](https://github.com/pnpm/pnpm/issues/18764).

- `pnpm install` no longer rejects the lockfile it wrote when a custom resolver in the pnpmfile resolves a dependency to a `link:` or local directory. pnpm accepts such an entry if the resolver still returns the same directory [#18758](https://github.com/pnpm/pnpm/issues/18758).

- `pnpm install --frozen-lockfile` no longer reports an `overrides` mismatch when a `file:`, `link:`, or `workspace:` override is respelled as an equivalent path, such as `./packages/extra/../dep` for `./packages/dep` [#18782](https://github.com/pnpm/pnpm/issues/18782).

- `pnpm install --frozen-lockfile` now accepts a lockfile that links to a workspace project whose directory is a symlink to a location outside the workspace [#18766](https://github.com/pnpm/pnpm/issues/18766).

- A filtered `pnpm install --frozen-lockfile` with `nodeLinker: hoisted` now fails on a replaced local tarball that a previously installed, unselected project depends on, also under `--prod` or `--no-optional`.

- `pnpm update` no longer drops the optional peer dependencies of an unchanged git dependency from the lockfile [#18757](https://github.com/pnpm/pnpm/issues/18757).

- With `lockfile.format: v13`, a package's `integrity` and registry `revision` are fields of the package entry, not of its `resolution`. This now includes a runtime's archive and a package with a registry revision. A runtime with an archive per platform records each archive's `integrity` in its variant, beside the archive's `resolution`.

#### Tools and crates

- `pnx crate:<name>`, `pnpm add -g crate:<name>`, and `crate:` development dependencies now skip crate releases younger than `minimumReleaseAge`, as installs do for npm packages. pnpm reads the publish time from the Cargo index. To exempt a crate, list it in `minimumReleaseAgeExclude` as `crate:<name>`.

- `aqua:` and `gh-release:` tools now install the files their archives ship as symbolic or hard links. For example, the WASI SDK's `clang`, a link to `clang-23`, is now installed.

- A `gh-release:` or `aqua:` tool now gets its commands linked into `node_modules/.bin` even when its archive contains a `package.json`, such as a `docs/package.json` in a flat archive [#18810](https://github.com/pnpm/pnpm/issues/18810).

- `pnpm update --latest` now updates the version requirements of `aqua:`, `gh-release:`, and `crate:` tools in `devDependencies`. `pnpm outdated` also reports newer releases of `crate:` tools in `devDependencies`.

#### Other commands and settings

- `pnpm pipeline` no longer skips caching a task whose `outputs` name a file or directory the project lacks.

- `pnpm pack` and `pnpm publish` accept a `publishConfig.directory` outside the package if it is inside the workspace, such as `../../dist/packages/foo` [#18578](https://github.com/pnpm/pnpm/issues/18578).

- `minimumReleaseAgeExcludePrune` and `trustPolicyExcludePrune` can now be set through `pnpm_config_*` environment variables and `--config.*` options [#18816](https://github.com/pnpm/pnpm/issues/18816).
