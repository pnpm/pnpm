---
id: update
title: pnpm update
---

Aliases: `up`, `upgrade`

`pnpm update` updates packages to their latest version based on the specified
range.

When used without arguments, updates all dependencies.

## TL;DR

| Command              | Meaning                                                                  |
|----------------------|--------------------------------------------------------------------------|
|`pnpm up`             | Updates all dependencies, adhering to ranges specified in `package.json` |
|`pnpm up --latest`    | Updates all dependencies to their latest versions                        |
|`pnpm up --tag next`  | Updates all dependencies to the versions behind their `next` tags        |
|`pnpm up foo@2`       | Updates `foo` to the latest version on v2                                |
|`pnpm up "@babel/*"` | Updates all dependencies under the `@babel` scope                        |

## What an update writes

Besides moving `pnpm-lock.yaml` to the newly resolved versions, `pnpm update` writes the new range back to the place the dependency is declared:

* In `package.json`, the range is moved onto the resolved version while the operator the dependency already declared is kept, so `^1.1.0` stays a caret range.
* A dependency declared through the [`catalog:` protocol](../catalogs.md) is not rewritten in `package.json`. The catalog entry it points at is updated instead, in `pnpm-workspace.yaml`.
* A dependency declared through the [`jsr:` protocol](../package-sources.md) keeps its `jsr:` prefix, and its range moves like an npm range.
* A dependency declared through a dist-tag, such as `"foo": "latest"`, keeps tracking the tag. The tag stays in `package.json` and only the lockfile moves to the version behind it, with `--latest` as well.
* Since v12.12.0, a [config dependency](../config-dependencies.md#how-to-update-config-dependencies) is updated too, and its new range is written to `pnpm-workspace.yaml`.
* A runtime (`node`, `deno`, `bun` declared in `devEngines.runtime`, `engines.runtime`, or through the `runtime:` / `tool:` protocol) and a package manager (`pnpm`, `npm`, `yarn`, `bun` declared in `devEngines.packageManager` or `packageManager`) are updated too, and their new versions or ranges are written back to `package.json` (and `pnpm-lock.yaml` when the pin is recorded there). A Node.js runtime range such as `>=20 <23` keeps its bounds when the updated stable version satisfies it. An `engines.pnpm` range moves with the pnpm pin, the way [`pnpm self-update`](./self-update.md) moves it.
* When [`cargo.enabled`](../cargo.md#cargoenabled) is `true`, Cargo dependencies in `Cargo.toml` and `Cargo.lock` are updated too. Pass `crate:<name>` (or `crate:<name>@<req>`) to target specific crates.
* Since v12.25.0, when [`cargo.enabled`](../cargo.md#cargoenabled) is `true`, `--latest` also moves the Rust release that a [toolchain file](../cargo.md#rust-toolchain) pins. Pass `rust` to update only the toolchain, or `!rust` to leave it out. The toolchain counts as a dev dependency, and [`update.ignoreDeps`](../settings/dependency-resolution.md#updateignoredeps) can hold it back.
* When [`python.enabled`](../python.md#pythonenabled) is `true`, Python dependencies in `pyproject.toml` and `pylock.toml` are updated too. Pass `pypi:<name>` (or `pypi:<requirement>`) to target specific Python distributions.

Recursive and filtered updates include standalone Python and Cargo workspace members. Python name patterns ignore case and treat runs of dots, underscores, and hyphens as one hyphen. Cargo selectors match both the dependency alias and the crate name.

* Since v12.6.0, a dependency whose specifier comes from a [`packageExtensions`](../settings/dependency-resolution.md#packageextensions) entry, a [`readPackage`](../pnpmfile.md#hooks) hook, or an [`override`](../settings/dependency-resolution.md#overrides) is not written to `package.json`. The lockfile keeps that specifier. `pnpm update` and `pnpm audit --fix=update` still move it inside the range.

An exact pin from one of those sources is left as it is. When that pin is a vulnerable version, `pnpm audit --fix=update` warns and points at `pnpm audit --fix`, which writes an override. An override is applied after `packageExtensions` and `readPackage`, so it replaces a specifier those supply.

Pass [`--no-save`](#--no-save) to update the lockfile only and leave the declared ranges alone.

Since v12.0.0, [`--patches`](#--patches) does something different
from all of this: it changes no version and no declared range, refreshing only
which registry artifact each locked version resolves to. That still rewrites
lockfile metadata (the `integrity`, the `revision`, and the package snapshot
around them), because artifact revisions may declare different dependencies. See
[Registry revisions](../registry-revisions.md).

## Updating to a specific version

In manual catalog mode, `pnpm update foo@2.0.0` moves a shared catalog entry from `^1.0.0` to `^2.0.0`. If you request a range, pnpm writes that range to the catalog entry. A version or range update fails if the entry points to a local directory.

`pnpm update <name>@<version>` fails with `ERR_PNPM_UPDATE_VERSION_ON_INDIRECT_DEP` when the package is not a direct dependency of any selected project. There is nowhere to record the version in that case; pin a transitive dependency through [`overrides`](../settings/dependency-resolution.md#overrides) instead. Ranges and tags are unaffected.

## Selecting dependencies with patterns

You can use patterns to update specific dependencies.

Update all `babel` packages:

```sh
pnpm update "@babel/*"
```

Update all dependencies, except `webpack`:

```sh
pnpm update "\!webpack"
```

Patterns may also be combined, so the next command will update all `babel` packages, except `core`:

```sh
pnpm update "@babel/*" "\!@babel/core"
```

## Updating GitHub Actions

[`pnpm outdated`](./outdated.md) can check the GitHub Actions referenced by the repository's workflow files for updates, and `pnpm update` can update them. This is opt-in for every command: pass [`--include-github-actions`](#--include-github-actions), or set [`update.githubActions`](../settings/dependency-resolution.md#updategithubactions) to `true` in `pnpm-workspace.yaml` to enable it by default.

Updated actions are pinned to exact commit hashes, with their release tags preserved in comments:

```yaml
- uses: actions/checkout@08c6903cd8c0fde910a37f88322edcfb5dd907a8 # v5.0.0
```

Local actions are followed rather than looked up: a `./`-relative reference, and
since v12.3.0 GitHub's self-repository spelling
(`uses: $/.github/actions/setup`), resolve inside the repository.

Checking for updates runs `git ls-remote` against every referenced repository. Actions whose refs cannot be read (for example, an action in a private repository) are skipped with a warning. If the actions are hosted on a different GitHub server (such as a GitHub Enterprise Server), set [`update.githubActionsServer`](../settings/dependency-resolution.md#updategithubactionsserver).

## Options

### --recursive, -r

Concurrently runs update in all subdirectories with a `package.json` (excluding
node_modules).

Usage examples:

```sh
pnpm --recursive update
# updates direct dependencies only
pnpm --recursive update --depth 0
# update typescript to the latest version in every package
pnpm --recursive update typescript@latest
```

### --recursive-update

* Default: **false**
* Type: **Boolean**

Makes an unfiltered `pnpm update` run recursively across every workspace
project, like `pnpm update -r`. It only takes effect inside a real workspace
(`pnpm-workspace.yaml` present); outside a workspace it has no effect. An
explicit `--recursive` / `--no-recursive` flag overrides the setting.

Can also be set with the `PNPM_CONFIG_RECURSIVE_UPDATE` environment variable or the
`recursiveUpdate` key in `pnpm-workspace.yaml`.

```sh
pnpm update --recursive-update
PNPM_CONFIG_RECURSIVE_UPDATE=true pnpm update
```

```yaml title="pnpm-workspace.yaml"
recursiveUpdate: true
```

### --depth &lt;number\>

* Default: **Infinity**
* Type: **Number**

How deep in the dependency tree to update. `0` updates direct dependencies only.

### --latest, -L

Update the dependencies to their latest stable version as determined by their `latest` tags (potentially upgrading the packages across major versions) as long as the version range specified in `package.json` is lower than the `latest` tag (i.e. it will not downgrade prereleases).

Since v12.6.0, `--latest` does not move a dependency past a specifier supplied by `packageExtensions`, a `readPackage` hook, or an override. The lockfile stays inside that specifier.

Since v12.23.0, `pnpm update --latest <name>` moves the override keyed by the bare name of a dependency it selects. The override keeps its range style, so `1.0.0` becomes the new exact version and `^1.0.0` becomes `^<new version>`. The `package.json` entry stays as it is. `pnpm update --interactive --latest` does the same for the dependencies you select. pnpm prints a warning when it cannot move the override, for example an `npm:` alias, a `$` reference, or a `catalog:` value. `--latest` without selectors leaves overrides alone.

A Cargo requirement keeps its operator when updated, so `~1.0` becomes `~1.1`
and `=1.0.0` stays exact. A requirement with only an upper bound, such as `<2`,
is kept while the new version matches it, and becomes a caret requirement, such
as `^2.0.0`, when `--latest` moves past it. A requirement in the selector, as in
`pnpm update crate:foo@^2`, replaces it. `savePrefix` and `saveExact` apply only
to new Cargo dependencies. Saved Cargo requirements omit build metadata.

A pinned Rust release keeps its form. `1.95.0` becomes the newest stable
version, `1.95` the newest stable minor line, and `nightly-2026-01-01` the
newest nightly. A channel that moves by itself, such as `stable`, stays as it is.

A Python requirement keeps its operator and precision too, so `~=1.0` becomes
`~=2.0` and `==1.*` becomes `==2.*`. A requirement with only an upper bound,
such as `<2`, or with several clauses, such as `>=1.0,<2`, becomes `>=2.0` when
`--latest` moves past it. A selected pre-release that the requirement does not
name, such as `1.4rc1` for `==1.*`, adds a clause that names it, as in
`==1.*,>=1.4rc1`. `savePrefix` and `saveExact` do not apply to Python
requirements.

### --tag &lt;tag\>

Added in: v12.23.0

Update the dependencies to the version behind the given dist-tag, and write
that version to `package.json` with the range operator the dependency already
declares. The tag's version is used even when it is lower than the installed
version. `pnpm up --tag next foo` does the same as `pnpm up foo@next`.

A dependency that tracks a dist-tag, such as `"foo": "latest"`, is switched to
the given tag. A dependency declared through the `catalog:`, `workspace:`, or
`npm:` protocol, through a named registry, or as a path or git URL, is not
rewritten. Config dependencies are not updated. A package that does not publish
the tag fails the update.

With `--global`, a package that does not publish the tag keeps its range, and
the other packages are updated. A global package also keeps its installed
version when the tag's version is lower.

The value must be a dist-tag name. A version or a range, such as `1.2.3` or
`*`, is rejected (`ERR_PNPM_UPDATE_INVALID_TAG`). `--tag` cannot be combined
with `--latest`, `--workspace`, `--patches`, or a selector that names a
version, such as `foo@2` (`ERR_PNPM_TAG_WITH_SPEC`).

### --patches

Added in: v12.0.0

Refresh [registry revisions](../registry-revisions.md) without changing any
package version: for every locked registry package, pnpm resolves current
metadata for the same `name@version`, and adopts the artifact the registry
selects now if that changed. Versions and declared ranges are left alone, but the
lockfile entry is rewritten as a whole (`integrity`, `revision`, and the package
snapshot around them), since revisions may declare different dependencies.

Cannot be combined with package selectors, `--latest`, `--tag`, `--interactive`,
or `--global` (`ERR_PNPM_PATCHES_WITH_SELECTOR`).

### --pnpr-server &lt;url\>

Added in: v12.0.0

Offload the resolution of a `--patches` refresh to a [pnpr](/pnpr) server, the
way [`pnprServer`](/pnpr/install-acceleration) does for an install.

### --global, -g

Update global packages. Packages from the pnpm 10 global layout are migrated to the current layout. After a successful migration, pnpm removes the old installation and its symlinks, shims, and hard-linked executables from `PNPM_HOME`.

### --workspace

Tries to link all packages from the workspace. Versions are updated to match the
versions of packages inside the workspace.

If specific packages are updated, the command will fail if any of the updated
dependencies are not found inside the workspace. For instance, the following
command fails if `express` is not a workspace package:

```sh
pnpm up -r --workspace express
```

### --prod, -P, --production

Only update packages in `dependencies` and `optionalDependencies`.

### --dev, -D

Only update packages in `devDependencies`.

### --no-optional

Don't update packages in `optionalDependencies`.

### --optional

Only update packages in `optionalDependencies`.

### --peer

Also update packages in `peerDependencies`. It cannot be combined with `--interactive` (`ERR_PNPM_INTERACTIVE_PEER_UNSUPPORTED`).

### --save-exact, -E

With `--latest` or `--tag`, write the resolved version to `package.json` without a range operator. A dependency that already declares a `^`, `~`, or exact range keeps that operator.

### --lockfile-only

Update `pnpm-lock.yaml` without downloading dependencies or changing `node_modules`.

### --lockfile-dir &lt;dir\>

The directory in which `pnpm-lock.yaml` is created. It cannot be combined with `--global`.

### --interactive, -i

Show outdated dependencies and select which ones to update.

For a package from a registry declared with [`serverType: pnpr`](../registries.md#servertype), the release notes between the installed and the offered version are shown below the list while the package is under the cursor.

With [`trustPolicy: no-downgrade`](../settings/dependency-resolution.md#trustpolicy), the list of dependencies offers only versions the trust policy accepts, and it has a `Trust` column. The `--global` list of package groups has no such column. The column names the strongest trust evidence of the offered version: `staged publish`, `trusted publisher`, `provenance`, or `none`. If a package in [`trustPolicyExclude`](../settings/dependency-resolution.md#trustpolicyexclude) is offered a version with weaker evidence than the installed one, the cell is yellow and also names the installed version's evidence.

Combined with `--global`, each [isolated install group](../global-packages.md#isolated-installations) is presented as one selectable item: packages that share a global installation update together as a unit.

### --long

Show package homepage or repository URLs in the interactive update list:

```sh
pnpm update --interactive --long
```

The URL column is hidden by default. This option fetches full package metadata
and only affects `--interactive`. It cannot be combined with `--global`, which
selects package groups.

### --no-save

Don't update the ranges in `package.json`.

### --changeset

After the update completes, write a [change intent](../versioning.md) (a changesets-compatible `.changeset/*.md` file) for affected workspace packages. Changes to `dependencies` or `optionalDependencies` get a `patch` bump, and changes to `peerDependencies` get a `major` bump. Packages that consume an updated catalog entry via the `catalog:` protocol are included. Private packages, packages without a name or a valid semver version, and packages listed in [`versioning.ignore`](../settings/versioning.md#versioningignore) or in the `ignore` array of `.changeset/config.json` are skipped. If neither the `.changeset` directory nor `versioning` in `pnpm-workspace.yaml` exists, a warning is printed and no changeset is generated.

Set [`update.changeset`](../settings/dependency-resolution.md#updatechangeset) to `true` in `pnpm-workspace.yaml` to enable this behavior by default.

### --no-changeset

Don't write a change intent, even when [`update.changeset`](../settings/dependency-resolution.md#updatechangeset) is `true`.

### --include-github-actions

Also update the GitHub Actions referenced by the repository's workflow files. See [Updating GitHub Actions](#updating-github-actions).

### Supply-chain policy flags

Added in: v12.3.0

`pnpm update` accepts the same policy overrides as `pnpm install` and `pnpm add`: `--trust-lockfile`, `--no-trust-lockfile`, [`--trust-policy`](../settings/dependency-resolution.md#trustpolicy), [`--trust-policy-exclude`](../settings/dependency-resolution.md#trustpolicyexclude), and [`--trust-policy-ignore-after`](../settings/dependency-resolution.md#trustpolicyignoreafter), so a policy can be relaxed or tightened for a single run without editing `pnpm-workspace.yaml`.

### --minimum-release-age &lt;minutes\>, --minimum-release-age-exclude &lt;package-spec\>

Added in: v12.23.0

Set [`minimumReleaseAge`](../settings/dependency-resolution.md#minimumreleaseage) and [`minimumReleaseAgeExclude`](../settings/dependency-resolution.md#minimumreleaseageexclude) for this run, as they do for [`pnpm install`](./install.md).

### --cpu, --os, --libc, --ignore-scripts, --ignore-pnpmfile

These work as they do for [`pnpm install`](./install.md).

### --filter &lt;package_selector\>

[Read more about filtering.](../filtering.md)
