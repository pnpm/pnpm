---
id: filtering
title: Filtering
---

Filtering allows you to restrict commands to specific subsets of packages.

pnpm supports a rich selector syntax for picking packages by name or by
relation.

Selectors may be specified via the `--filter` (or `-F`) flag:

```sh
pnpm --filter <package_selector> <command>
```

## Matching

### --filter &lt;package_name>

To select an exact package, just specify its name (`@scope/pkg`) or use a
pattern to select a set of packages (`@scope/*`).

Examples:

```sh
pnpm --filter "@babel/core" test
pnpm --filter "@babel/*" test
pnpm --filter "*core" test
```

Specifying the scope of the package is optional, so `--filter=core` will pick `@babel/core` if `core` is not found.
However, if the workspace has multiple packages with the same name (for instance, `@babel/core` and `@types/core`),
then filtering without scope will pick nothing.

### --filter &lt;package_name>...

To select a package and its dependencies (direct and non-direct), suffix the
package name with an ellipsis: `<package_name>...`. For instance, the next
command will run tests of `foo` and all of its dependencies:

```sh
pnpm --filter foo... test
```

You may use a pattern to select a set of root packages:

```sh
pnpm --filter "@babel/preset-*..." test
```

### --filter &lt;package_name>^...

To ONLY select the dependencies of a package (both direct and non-direct),
suffix the name with the aforementioned ellipsis preceded by a chevron. For
instance, the next command will run tests for all of `foo`'s
dependencies:

```sh
pnpm --filter "foo^..." test
```

### --filter ...&lt;package_name>

To select a package and its dependent packages (direct and non-direct), prefix
the package name with an ellipsis: `...<package_name>`. For instance, this will
run the tests of `foo` and all packages dependent on it:

```sh
pnpm --filter ...foo test
```

### --filter "...^&lt;package_name>"

To ONLY select a package's dependents (both direct and non-direct), prefix the
package name with an ellipsis followed by a chevron. For instance, this will
run tests for all packages dependent on `foo`:

```sh
pnpm --filter "...^foo" test
```

### --filter `./<glob>`, --filter `{<glob>}`

A glob pattern relative to the current working directory matching projects.

```sh
pnpm --filter "./packages/**" <cmd>
```

Includes all projects that are under the specified directory.

It may be used with the ellipsis and chevron operators to select
dependents/dependencies as well:

```sh
pnpm --filter ...{<directory>} <cmd>
pnpm --filter {<directory>}... <cmd>
pnpm --filter ...{<directory>}... <cmd>
```

It may also be combined with `[<since>]`. For instance, to select all changed
projects inside a directory:

```sh
pnpm --filter "{packages/**}[origin/master]" <cmd>
pnpm --filter "...{packages/**}[origin/master]" <cmd>
pnpm --filter "{packages/**}[origin/master]..." <cmd>
pnpm --filter "...{packages/**}[origin/master]..." <cmd>
```

The pattern language is the usual one: `*` and `?` match within one path
segment, `**` crosses segments, and a character class such as `[ab]` matches one
of the listed characters. Neither `*` nor `?` matches a name that begins with a
dot, so `packages/*` skips `packages/.cache`. Name a dot-prefixed directory
explicitly to select it.

Or you may select all packages from a directory with names matching the given
pattern:

```sh
pnpm --filter "@babel/*{components/**}" <cmd>
pnpm --filter "@babel/*{components/**}[origin/master]" <cmd>
pnpm --filter "...@babel/*{components/**}[origin/master]" <cmd>
```

#### legacyDirFiltering

* Default: **false**
* Type: **Boolean**

`{<dir>}` is matched as a glob pattern: `{packages/*}` selects the projects one
level below `packages/`, and it takes a `**` to reach deeper. Set
`legacyDirFiltering` to `true` in `pnpm-workspace.yaml` to restore the older
behavior, where the selector named a directory and matched **every** project in
the subtree below it:

```yaml title="pnpm-workspace.yaml"
legacyDirFiltering: true
```

The setting only applies to the selectors you write. The workspace-root
selectors pnpm generates for itself (the `!{<workspace-root>}` a recursive
`run` / `exec` / `add` / `test` appends, and the `{<workspace-root>}` that
`--workspace-root` appends) are always matched as globs.

### --filter "[&lt;since>]"

Selects all the packages changed since the specified commit/branch. May be
suffixed or prefixed with `...` to include dependencies/dependents.

For example, the next command will run tests in all changed packages since
`master` and on any dependent packages:

```sh
pnpm --filter "...[origin/master]" test
```

Since v12.7.0, `<since>` is compared against the commit where the current
branch forked from it (the merge base), so projects changed only by newer
commits on `<since>` are not selected. Uncommitted changes are still included.
In a shallow clone that lacks the merge base, pnpm compares against `<since>`
directly.

This selector requires Git 2.24 or newer.

A project also counts as changed when:

* a version it takes from a [catalog](catalogs.md) changes in
  `pnpm-workspace.yaml`, including a catalog entry that an
  [`overrides`](./settings/dependency-resolution.md#overrides) entry points
  its dependency at;
* files were moved out of it and git detects the move as a rename.

### --fail-if-no-match

The CLI exits with a non-zero code if no packages have matched the filters. Since v13.0.0, this is the default, set by the [`failIfNoMatch` setting].
`--no-fail-if-no-match` turns off this error for one command, which then runs with no projects selected.

[`failIfNoMatch` setting]: workspaces.md#failifnomatch

### --filter "&lt;package_selector>>&lt;dependency>" {#dependency-selectors}

Since v12.29.0, `pnpm install` can install only some direct dependencies of
the selected projects. Write the dependency after a `>`:

```sh
pnpm install --filter ".>eslint"
pnpm install --filter ".>vale" --filter ".>cargo-nextest"
pnpm install --filter "app>@types/*"
```

The dependency is a name or a glob. Add `:prod`, `:dev`, or `:optional` to
select only `dependencies`, `devDependencies`, or `optionalDependencies`. The
name can be left out when a group is given:

```sh
pnpm install --filter "app>:prod"
pnpm install --filter "tools>*:dev"
```

pnpm installs the selected dependencies and their dependencies from the
lockfile, as `--frozen-lockfile` does. It fails if the lockfile is out of
date, or if a selector matches no direct dependency.

* A project selected by a selector without `>` gets all of its dependencies.
* Every other project of the install, the workspace root included, gets only
  the dependencies a selector names for it.
* Dependencies that are not selected are removed from `node_modules`. The next
  `pnpm install` without such a selector installs them again.
* [`verifyDepsBeforeRun`](./settings/build.md#verifydepsbeforerun)
  checks the installed dependencies against the same selectors. When it
  installs, it repeats them.

Quote the selector, because `>` redirects output in a shell. Only `--filter`
accepts this form, and only `pnpm install` runs it. It cannot be combined with
`--filter-prod`, `--lockfile-only`, `--fix-lockfile`, `--no-frozen-lockfile`,
`--dry-run`, `virtualStoreOnly`, `excludeLinksFromLockfile`,
`sharedWorkspaceLockfile: false`, or `enableModulesDir: false` without the
global virtual store.

## Excluding

Any of the filter selectors may work as exclusion operators when they have a
leading "!". In zsh (and possibly other shells), "!" should be escaped: `\!`.

For instance, this will run a command in all projects except for `foo`:

```sh
pnpm --filter=!foo <cmd>
```

And this will run a command in all projects that are not in the `lib`
directory or below it:

```sh
pnpm --filter='!./lib/**' <cmd>
```

Since v12.7.0, selectors are evaluated in the order they are given, so a later
inclusion can bring back a project that an earlier exclusion removed:

```sh
pnpm --filter "!./packages/**" --filter @scope/core <cmd>
```

## Multiplicity

When packages are filtered, every package is taken that matches at least one of
the inclusion selectors, unless a later [exclusion](#excluding) removes it. When
the first selector is an exclusion, filtering starts from every project in the
workspace. You can use as many filters as you want:

```sh
pnpm --filter ...foo --filter bar --filter baz... test
```

## --filter-prod &lt;filtering_pattern>

Acts the same as `--filter` but omits `devDependencies` when selecting dependency projects
from the workspace.

## --test-pattern &lt;glob>

`test-pattern` allows detecting whether the modified files are related to tests.
If they are, the dependent packages of such modified packages are not included.

This option is useful with the "changed since" filter. For instance, the next
command will run tests in all changed packages, and if the changes are in the
source code of the package, tests will run in the dependent packages as well:

```sh
pnpm --filter="...[origin/master]" --test-pattern="test/*" test
```

To set it for every command, use the `testPattern` setting in
`pnpm-workspace.yaml`:

* Default: **[]**
* Type: **string[]**

## --changed-files-ignore-pattern &lt;glob>

Prefix a pattern with `!` to keep matching files. A later pattern can override an earlier match.

Allows to ignore changed files by glob patterns when filtering for changed projects since the specified commit/branch.

Usage example:

```sh
pnpm --filter="...[origin/master]" --changed-files-ignore-pattern="**/README.md" run build
```

To set it for every command, use the `changedFilesIgnorePattern` setting in
`pnpm-workspace.yaml`:

* Default: **[]**
* Type: **string[]**
