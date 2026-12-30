---
id: list
title: pnpm list
---

Aliases: `ls`

This command will output all the versions of packages that are installed, as
well as their dependencies, in a tree-structure.

Positional arguments are `name-pattern@version-range` identifiers, which will
limit the results to only the packages named. For example,
`pnpm list "babel-*" "eslint-*" semver@5`.

Since v12.7.0, running `pnpm list` inside a workspace project lists only that
project. Use [`--recursive`](#--recursive--r) or [`--filter`](#--filter-package_selector)
to list other workspace projects.

## Options

### --recursive, -r

Perform command on every package in subdirectories or on every workspace
package, when executed inside a workspace.

Workspace projects are listed in dependency order: a project appears after the
workspace projects it depends on. Pass [`--no-sort`](./recursive.md#--no-sort) to
keep workspace order, or [`--reverse`](./recursive.md#--reverse) to list
dependents first. Combine `--no-sort` with `--reverse` to list projects in reverse workspace order.

### --json

Log output in JSON format. The `unsavedDependencies` field lists packages
present in the project's own modules directory that its lockfile entry does
not record. [`--lockfile-only`](#--lockfile-only) omits this field.

### --long

Show extended information. `pnpm ll` and `pnpm la` are shorthands for `pnpm list --long`.

### --lockfile-only

Read package information from the lockfile instead of checking the actual `node_modules` directory. This is useful for quickly inspecting what would be installed without requiring a full installation.

With [`gitBranchLockfile`](../settings/store.md#gitbranchlockfile) enabled, pnpm
selects the lockfile the same way as `pnpm install`.

With `--find-by`, finder callbacks can read manifests from the configured store
even when `node_modules` is absent. Run `pnpm fetch` first if the packages have
not been downloaded.

### --parseable

Outputs package directories in a parseable format instead of their tree view.

### --global, -g

List packages in the global install directory instead of in the current project.

### --depth &lt;number\>

Max display depth of the dependency tree.

`pnpm ls --depth 0` (default) will list direct dependencies only.
`pnpm ls --depth -1` will list projects only. Useful inside a workspace when
used with the `-r` option.
`pnpm ls --depth Infinity` will list all dependencies regardless of depth.

### --prod, -P

Display only the dependency graph for packages in `dependencies` and
`optionalDependencies`.

### --dev, -D

Display only the dependency graph for packages in `devDependencies`.

### --no-optional

Don't display packages from `optionalDependencies`.

### --optional

Include packages from `optionalDependencies`.

### --only-projects

Display only dependencies that are also projects within the workspace.

### --exclude-peers

Exclude peer dependencies from the results (but dependencies of peer dependencies are not ignored).

### --filter &lt;package_selector\>

[Read more about filtering.](../filtering.md)

import FindBy from '../settings/_findBy.mdx'

<FindBy />
