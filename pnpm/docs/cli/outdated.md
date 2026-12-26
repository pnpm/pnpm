---
id: outdated
title: pnpm outdated
---

Checks for outdated packages, runtimes (`node`, `deno`, `bun` declared in
`devEngines.runtime`, `engines.runtime`, or through the `runtime:` / `tool:`
protocol), package managers (`pnpm`, `npm`, `yarn`, `bun` declared in
`devEngines.packageManager` or `packageManager`), Cargo crates (`Cargo.toml`
when [`cargo.enabled`](../cargo.md#cargoenabled) is `true`), and Python packages
(`pyproject.toml` when [`python.enabled`](../python.md#pythonenabled) is
`true`). The check can be limited to a subset of the declared dependencies,
runtimes, or package managers by providing arguments, including `crate:<name>`
for Cargo crates and `pypi:<name>` for Python packages. Patterns support `*`
wildcards, and a leading `!` excludes matching names. Python selectors ignore case and treat runs of dots, underscores, and hyphens as one hyphen. Cargo selectors match both the dependency alias and the crate name.

Since v12.25.0, with `cargo.enabled`, `pnpm outdated` also lists the Rust
release that a [toolchain file](../cargo.md#rust-toolchain) pins, as `rust`,
when a newer release of its channel is out. Select it with `rust` or leave it
out with `!rust`. `--compatible` does not list it, because a pinned release
moves only with [`pnpm update --latest`](./update.md#--latest--l).

Inside a workspace, `pnpm outdated` checks all workspace projects by default, even from a member directory. Use `pnpm --no-recursive outdated` to check only the current project.

`pnpm outdated` exits with code 1 when any dependency is outdated.
Without a lockfile, the `Current` column shows the version installed in
`node_modules`. If the dependency is not installed, it shows the lowest version
allowed by the declared range. Cargo and Python checks still require their
ecosystem lockfiles.

The `Latest` column shows the highest of the version the declared specifier
resolves to and the version the `latest` dist-tag points to. If the installed
version is a prerelease, pnpm also considers the dist-tag that points to the
newest version of the same prerelease channel, such as `next` pointing to
`3.0.0-rc.1` when `3.0.0-rc.0` is installed. `pnpm update --latest` does not
follow prerelease channel dist-tags.

Examples:
```sh
pnpm outdated
pnpm outdated "*gulp-*" @babel/core
```

## Options

### --recursive, -r

Check for outdated dependencies in every package found in subdirectories, or in
every workspace package when executed inside a workspace.

The table and list formats do not split a package's row by the dependency type
the projects declare it as. The `Dependents` column names the projects that use
a package only if they declare it in `package.json` with different specifiers,
have it at different versions, or some other project that declares it is up to
date. For Cargo and Python dependencies, only different versions make the
column name projects. The column is left out when no package needs it.
`--format json` lists every dependent.

Added in: v12.30.0

### --filter &lt;package_selector\>

[Read more about filtering.](../filtering.md)

### --global, -g

List outdated global packages.

### --long

Print details. For packages from npm registries, this adds an `Age` column with the time since the latest version was published, in its largest whole unit: `45m`, `3h`, `12d`, `5mo`, or `2y`. A month counts as 30 days and a year as 365 days. If [`referenceTime`](../settings/dependency-resolution.md#referencetime) is set, the age counts back from it. With `--json`, each entry's `latestManifest` gets a `publishedAt` timestamp.

### --format &lt;format\>

* Default: **table**
* Type: **table**, **list**, **json**

Prints the outdated dependencies in the given format.

### --json

Shorthand for `--format json`.

### --no-table

Shorthand for `--format list`.

### --compatible

Prints only versions that satisfy specifications in `package.json`.

### --dev, -D

Checks only `devDependencies`.

### --prod, -P, --production

Checks only `dependencies` and `optionalDependencies`.

### --no-optional

Doesn't check `optionalDependencies`.

### --optional

Checks `optionalDependencies`.

### --sort-by

Specifies the order in which the output results are sorted. Currently only the value `name` is accepted. By default, results are sorted by the size of the version change, then by name.

### --notes

Print the release notes between the current and the latest version below each outdated package. Notes are read from registries declared with [`serverType: pnpr`](../registries.md#servertype). The notes of a release that published several packages are printed once, above the notes of the versions it published. Between two stable versions, the notes of prereleases are left out. With `--json`, each entry gets a `releaseNotes` field.

### --include-github-actions

Also check the GitHub Actions referenced by the repository's workflow files for updates. You can enable this by default by setting [`update.githubActions`](../settings/dependency-resolution.md#updategithubactions) to `true` in `pnpm-workspace.yaml`. See [Updating GitHub Actions](./update.md#updating-github-actions).
