---
id: licenses
title: pnpm licenses
---

Aliases: `licences`

Checks the licenses of project dependencies.

```sh
pnpm licenses list
```

`pnpm licenses` without a subcommand fails with `ERR_PNPM_LICENCES_NO_SUBCOMMAND`.

## Commands

### list

Aliases: `ls`

List licenses for project dependencies.

The command requires a lockfile and selects it the same way as `pnpm install`.
With [`gitBranchLockfile`](../settings/store.md#gitbranchlockfile) enabled, it
prefers the current branch's lockfile over `pnpm-lock.yaml`. When
[branch lockfile merging](../settings/store.md#mergegitbranchlockfilesbranchpattern)
is active, the report includes dependencies from the merged lockfiles.

A workspace project not yet recorded in the lockfile has no licenses to list.
When no licenses match, text output says `No licenses in packages found` and
`--json` outputs `{}`.

For downloaded Node.js, Deno, and Bun runtimes, the command reports the runtime project's declared MIT license. Bundled third-party components may have their own licenses. If a frozen store contains an older runtime manifest without a license, reinstall the runtime with store writes enabled to update it.

When `node_modules` is absent, pnpm reads package metadata and license files from
the configured store. Run `pnpm fetch` to populate the store from the lockfile.
Packages missing from both the installation and the store are reported with an
`Unknown` license.

At the workspace root, `pnpm licenses list` reports licenses across all workspace projects by default.
Inside a member directory it lists only that project's dependencies. Use [`--recursive`](#--recursive--r) or [`--filter`](#--filter-package_selector)
to include other workspace projects.

A package resolved from a [named registry](../registries.md#prefix) is reported separately from a package of the same name and version that came from another registry. The registry alias is shown next to the package name in the table output and is exposed as the `registryName` field with `--json`.

## Options

### --recursive, -r

List the licenses of the dependencies of every workspace project.

### --dev, -D

Check only "devDependencies".

### --json

Show information in JSON format.

### --long

Show the author, description, and homepage of each package.

### --no-optional

Don't check packages from `optionalDependencies`.

### --optional, -O

Check only `optionalDependencies`.

### --prod, -P, --production

Check only `dependencies` and `optionalDependencies`.

### --filter &lt;package_selector\>

[Read more about filtering.](../filtering.md)
