---
id: dependency-resolution
title: "Dependency Resolution Settings"
sidebar_label: "Dependency resolution"
---

### overrides

This field allows you to instruct pnpm to override any dependency in the
dependency graph, including peer dependencies. This is useful for enforcing all your packages to use a single
version of a dependency, backporting a fix, replacing a dependency with a fork, or
removing an unused dependency.

The overrides field can only be set at the root of the project. A relative `file:` override is resolved from that root. The lockfile may use a shorter relative path to the same directory.

An example of the `overrides` field:

```yaml title="pnpm-workspace.yaml"
overrides:
  "foo": "^1.0.0"
  "quux": "npm:@myorg/quux@^1.0.0"
  "bar@^2.1.0": "3.0.0"
  "qar@1>zoo": "2"
```

You may specify the package the overridden dependency belongs to by
separating the package selector from the dependency selector with a ">", for
example `qar@1>zoo` will only override the `zoo` dependency of `qar@1`, not for
any other dependencies. A selector can name only one parent.

Both the parent selector and the target selector support `*` wildcard patterns on package names:

```yaml title="pnpm-workspace.yaml"
overrides:
  "@esbuild/*:optional": "-"
  "@mui/*>react:peer": "^17.0.0 || ^18.0.0"
```

#### Override key syntax

Tools that read `overrides` can parse each key using this [ABNF grammar](https://www.rfc-editor.org/rfc/rfc5234). The `%s` prefix marks [case-sensitive literals](https://www.rfc-editor.org/rfc/rfc7405).

```abnf
override-key = [package-selector ">"] package-selector [dependency-type]
package-selector = package-name ["@" specifier]
package-name = ["@" 1*name-char "/"] 1*name-char
name-char = ALPHA / DIGIT / "-" / "_" / "." / "!" / "~" / "*" / "'" / "(" / ")"
specifier = <possibly empty dependency specifier containing no colon>
dependency-type = %s":prod" / %s":optional" / %s":peer"
```

Apply these rules to the decoded YAML key:

1. Trim surrounding whitespace. A `>` separates parent and target when it has a preceding character other than an ASCII space, `|`, or `@`. Reject keys with more than one such separator. Trim the parent and target separately.
2. Read a dependency type only at the end of the target. Within each package selector, the first `@` after the initial character introduces the specifier. This preserves the leading `@` of a scoped name.
3. An unscoped name cannot start with `.`, `-`, or `_`, or equal `node_modules` or `favicon.ico` (case-insensitive). In a scoped name, the part after `/` cannot start with `.`.
4. Keep an absent specifier distinct from an empty one. An empty specifier is valid only for a [convergence override](#convergence-overrides) on a single package name without a wildcard or dependency type.

| Key | Parent | Target | Target specifier | Dependency type |
| --- | --- | --- | --- | --- |
| `leaf@>1` | absent | `leaf` | `>1` | absent |
| `top@>=1>leaf:peer` | `top` with specifier `>=1` | `leaf` | absent | `peer` |
| `@scope/*:optional` | absent | `@scope/*` | absent | `optional` |
| `leaf@` | absent | `leaf` | empty | absent |

For example, `top:peer>leaf` is invalid because the suffix is on the parent. `top>middle>leaf` is invalid because it names two parents.

#### Dependency-type selectors

By default, an override applies to `dependencies`, `devDependencies`, `optionalDependencies`, and `peerDependencies`. Append a [Dependency Selector Syntax](https://docs.vlt.sh/cli/selectors) pseudo-selector to the target to restrict the override to one dependency group:

- `:prod` matches only `dependencies`.
- `:optional` matches only `optionalDependencies`.
- `:peer` matches only `peerDependencies`.

```yaml title="pnpm-workspace.yaml"
overrides:
  "foo:prod": "^2.0.0"
  "@esbuild/*:optional": "-"
  "react-dom>react:peer": "^18.0.0 || ^19.0.0"
```

When an override removes an entry from `optionalDependencies` with `"-"`, pnpm also removes any duplicate declaration of that package from `dependencies` in the same manifest.

To keep an overridden version in sync with the version used elsewhere in your workspace, define the version in a [catalog](../catalogs.md) and reference it with the `catalog:` protocol. This way the version is maintained in a single place and referenced from both your dependencies and your overrides:

```yaml title="pnpm-workspace.yaml"
catalog:
  foo: "^1.0.0"

overrides:
  foo: "catalog:"
```

You may also reference a named catalog with `catalog:<name>`. See [Catalogs](../catalogs.md) for more details.

A wildcard target with a `catalog:` value overrides each matching dependency with its own catalog entry. Dependencies the catalog has no entry for are not overridden. An install fails if the wildcard matches no entry in the catalog.

```yaml title="pnpm-workspace.yaml"
catalogs:
  scope:
    "@scope/core": "2.1.0"
    "@scope/utils": "2.1.3"

overrides:
  "parent>@scope/*": "catalog:scope"
```

The lockfile records one override per matched catalog entry, such as `parent>@scope/core`. Another override can't match a package that such a wildcard takes from the catalog, unless precedence settles the two by their parent selectors. For example, `parent>@scope/core` or `parent>@scope/*:prod` next to the override above fails the install. `@scope/core` with no parent works, because the override with a parent wins.

If you find that your use of a certain package doesn't require one of its dependencies, you may use `-` to remove it. For example, if package `foo@1.0.0` requires a large package named `bar` for a function that you don't use, removing it could reduce install time:

```yaml title="pnpm-workspace.yaml"
overrides:
  "foo@1.0.0>bar": "-"
```

This feature is especially useful with `optionalDependencies`, where most optional packages can be safely skipped.

#### Override precedence

When several overrides match a dependency, pnpm applies the most specific one:

1. An override with a parent selector beats one without.
2. A parent name without a wildcard beats one with a wildcard.
3. A target name without a wildcard beats one with a wildcard.
4. A target with a dependency type beats one without.
5. A range that the other override's range contains beats it.

If no single override wins by these rules, pnpm applies the one that comes first in `overrides`. If their values differ, an install that resolves the whole dependency graph prints a warning that names the competing overrides. For example, `foo@>=1.0.0 <1.5.0` and `foo@>=1.3.0 <2` both match a dependency on `foo@^1.0.0`, and neither range contains the other.

#### Convergence overrides

A selector with an **empty range**, `"pkg@"`, is a convergence override. Unlike a regular override, which rewrites every matching edge unconditionally, a convergence override rewrites a dependency edge only when its version satisfies the range that edge declares:

```yaml title="pnpm-workspace.yaml"
overrides:
  "form-data@": 4.0.6
```

With the above, a dependency that declares `form-data: "^4.0.5"` is pinned to `4.0.6`, while one that declares `^3.0.0` keeps its own resolution. This lets compatible consumers converge on a single version, now and for any dependent added in the future, without forcing an incompatible version on the rest of the graph.

Rules:

- The value must be an **exact version**. A range, a dist-tag, or a `-` removal fails with `ERR_PNPM_INVALID_CONVERGENCE_OVERRIDE`. A `catalog:` reference is allowed as long as the catalog entry resolves to an exact version.
- Only plain semver edges participate. Edges declared with `workspace:`, `catalog:`, `npm:`, a dist-tag, or a git/URL specifier have no meaningful "satisfies" relation and are left untouched.
- Convergence overrides cannot be combined with a parent selector: `"parent>pkg@"` is rejected.
- A regular override always wins over a convergence override for the same edge.

When a full resolution finds that every declared range also admits a newer version, pnpm warns that the override is stale and names the version to converge on instead. The check counts the ranges your projects declare in every dependency field and the ranges your dependencies declare in `dependencies`, `optionalDependencies`, and `peerDependencies`.

#### Overriding peer dependencies

Overrides also apply to `peerDependencies`. Use `:peer` on the target selector to target only `peerDependencies` without overriding direct or transitive runtime dependencies of the same name:

- **Version ranges** (e.g., `^1.0.0`, `*`), **workspace**, and **catalog** protocols: the peer dependency range is replaced in `peerDependencies`.
- **Non-range specifiers** such as `link:`, `file:`, or `npm:` protocols: `peerDependencies` is left unchanged (so an untyped override like `"foo": "file:./foo.tgz"` replaces `foo` in `dependencies` without wiping out consumers' peer version ranges).
- **Removal** (`-`): the peer dependency (and its `peerDependenciesMeta` entry) is removed.

For example, to widen the `react` peer dependency of `react-dom`, or to allow any version for `@babel/*` peer dependencies:

```yaml title="pnpm-workspace.yaml"
overrides:
  "react-dom>react:peer": "^18.0.0 || ^19.0.0"
  "@babel/*:peer": "*"
```

To replace a package's peer dependency with a direct dependency, add the dependency in [`packageExtensions`](#packageextensions) and remove the peer declaration with `:peer`:

```yaml title="pnpm-workspace.yaml"
packageExtensions:
  react-dom:
    dependencies:
      react: "18.3.1"

overrides:
  "react-dom>react:peer": "-"
```

#### overrides.rules and overrides.unused

Put selectors under `overrides.rules` to configure unused overrides alongside them. Use `rules: {}` for an empty map. Without `rules`, a key named `unused` refers to a package.

```yaml title="pnpm-workspace.yaml"
overrides:
  unused: ignore
  rules:
    example-tool: ^2.0.0
```

`overrides.unused` accepts `warn` (the default) or `ignore`. The warning follows the same rules as `warnUnusedOverrides`. When a file sets both, `overrides.unused` wins.

### warnUnusedOverrides

Deprecated: use [`overrides.unused`](#overridesrules-and-overridesunused) instead, with the selectors under `overrides.rules`. `warnUnusedOverrides: true` is `overrides.unused: warn`, and `false` is `overrides.unused: ignore`. pnpm 13 does not read `warnUnusedOverrides`.

* Default: **true**
* Type: **Boolean**

When `true`, an install that resolves the whole dependency graph warns about every entry in [`overrides`](#overrides) that matched no dependency, in one line such as `2 overrides matched no dependency: foo, parent>child`.

Only the entries that `pnpm-workspace.yaml` or a local file it includes declares are reported. Entries a config dependency or an `updateConfig` hook adds are not. Convergence overrides are not reported either, since pnpm warns about them when they go stale, and neither are removal overrides (`"-"`), which leave nothing to match against. An override that applied nowhere only because it [came later in `overrides`](#override-precedence) is not reported either, since the precedence warning names it.

### packageExtensions

The `packageExtensions` fields offer a way to extend the existing package definitions with additional information. For example, if `react-redux` should have `react-dom` in its `peerDependencies` but it has not, it is possible to patch `react-redux` using `packageExtensions`:

```yaml title="pnpm-workspace.yaml"
packageExtensions:
  react-redux:
    peerDependencies:
      react-dom: "*"
```

The keys in `packageExtensions` are package names or package names and semver ranges, so it is possible to patch only some versions of a package:

```yaml title="pnpm-workspace.yaml"
packageExtensions:
  react-redux@1:
    peerDependencies:
      react-dom: "*"
```

The following fields may be extended using `packageExtensions`: `dependencies`, `optionalDependencies`, `peerDependencies`, and `peerDependenciesMeta`.

A bigger example:

```yaml title="pnpm-workspace.yaml"
packageExtensions:
  express@1:
    optionalDependencies:
      typescript: "2"
  fork-ts-checker-webpack-plugin:
    dependencies:
      "@babel/core": "1"
    peerDependencies:
      eslint: ">= 6"
    peerDependenciesMeta:
      eslint:
        optional: true
```

:::tip

Together with Yarn, we maintain a database of `packageExtensions` to patch broken packages in the ecosystem.
If you use `packageExtensions`, consider sending a PR upstream and contributing your extension to the [`@yarnpkg/extensions`] database.

:::

[`@yarnpkg/extensions`]: https://github.com/yarnpkg/berry/blob/master/packages/yarnpkg-extensions/sources/index.ts

### ghReleaseTools

Added in: v12.27.0

* Default: **undefined**
* Type: **Object**

Describes the releases of a repository that a [`gh-release:`](../tools.md#tools-from-github-releases) tool is installed from. Use it when pnpm picks the wrong asset or command, or cannot pick one. Each key is the `<owner>/<repository>` of the specifier.

```yaml title="pnpm-workspace.yaml"
ghReleaseTools:
  acme/widget:
    asset: widget-{{.Version}}-{{.Arch}}-{{.OS}}.{{.Format}}
    format: tar.gz
    replacements:
      amd64: x86_64
      arm64: aarch64
      darwin: apple-darwin
      linux: unknown-linux-musl
      windows: pc-windows-msvc
    files:
      - name: widget
        src: widget-{{.Version}}/bin/widget
    overrides:
      - goos: windows
        format: zip
```

The fields are those of an [aqua registry entry](https://aquaproj.github.io/docs/reference/registry-config/), with its [templates](https://aquaproj.github.io/docs/reference/registry-config/template). An entry that works can be contributed to the aqua registry, and the tool then installs with `aqua:`.

Each field replaces one part of what pnpm finds on its own:

| Field | Meaning |
| --- | --- |
| `asset` | The template of the asset's file name. Without it, pnpm picks the asset by its name. |
| `format` | The archive format: `tar.gz`, `tar.xz`, `tar.zst`, `zip`, `gz`, or `raw` for a program released on its own. Without it, the asset's extension gives the format. When several assets fit a platform, pnpm takes the one in this format. |
| `append_ext` | `false` keeps `asset` as written. Otherwise, when `format` is set, pnpm appends it to an asset name that has no archive extension. |
| `complete_windows_ext` | `false` keeps the names of a Windows asset and its programs as written. Otherwise pnpm appends `.exe` to one that has no extension. |
| `files` | The tool's commands. Each has a `name`, and a `src` template when its program is not at the top of the archive under that name. Without `files`, the command is the dependency's name, and pnpm downloads each archive to find its program. |
| `replacements` | What `{{.OS}}` and `{{.Arch}}` render in place of `linux`, `darwin`, `windows`, `amd64`, and `arm64`. |
| `overrides` | The fields above for single platforms. An item applies to the platforms its `goos` (`linux`, `darwin`, or `windows`) and `goarch` (`amd64` or `arm64`) name. The first item that applies is used. |
| `supported_envs` | The platforms the tool is installed on: operating systems, architectures, `<system>/<architecture>` pairs, or `all`. |
| `version_prefix` | What a release tag has before its version, such as `widget-` for `widget-1.2.3`. pnpm skips the tags without it. |

pnpm rejects any other field. A `gh-release:` tool is always downloaded from the releases of its own repository.

When an entry changes, pnpm keeps the version of the repository's locked tools and resolves their downloads again. `pnpm install --frozen-lockfile` fails until the lockfile is updated.

Set `ghReleaseTools` in `pnpm-workspace.yaml`. pnpm ignores it in the global configuration file. `pnx` reads the entries of the project it runs in.

### allowedDeprecatedVersions

This setting allows muting deprecation warnings of specific packages.

Example:

```yaml title="pnpm-workspace.yaml"
allowedDeprecatedVersions:
  express: "1"
  request: "*"
```

With the above configuration pnpm will not print deprecation warnings about any version of `request` and about v1 of `express`.

### update

Settings in this section tune the [`pnpm update`](../cli/update.md) and [`pnpm outdated`](../cli/outdated.md) commands.

#### update.ignoreDeps

Sometimes you can't update a dependency. For instance, the latest version of the dependency started to use ESM but your project is not yet in ESM. Annoyingly, such a package will always be printed out by the `pnpm outdated` command and updated, when running `pnpm update --latest`. However, you may list packages that you don't want to upgrade in the `ignoreDeps` field:

```yaml title="pnpm-workspace.yaml"
update:
  ignoreDeps:
  - load-json-file
```

Patterns are also supported, so you may ignore any packages from a scope: `@babel/*`.

The ignored packages still update when you name them, as in `pnpm update load-json-file`. They stay unchanged when every selector is negated, as in `pnpm update '!webpack'`.

When [`cargo.enabled`](../cargo.md#cargoenabled) is `true`, a pattern also matches Cargo dependencies, by alias or by crate name. An ignored crate and an ignored Rust toolchain (`rust`) stay unchanged even when you name them, as in `pnpm update crate:serde`. Remove them from `ignoreDeps` to update them.

Since v12.30.0, when GitHub Actions are checked, as with [`update.githubActions`](#updategithubactions), a pattern shaped like `owner/repo`, such as `actions/checkout` or `actions/*`, also matches actions. An exception such as `!actions/checkout` keeps that action out of the ignore list. A pattern without a wildcard also covers the actions under that repository, such as `actions/cache/save`. An ignored action stays unchanged even when you name it.

#### update.changeset

* Default: **false**
* Type: **Boolean**

When `true`, `pnpm update` and [`pnpm audit --fix=update`](../cli/audit.md#--fix) write a [change intent](../versioning.md) after updating workspace manifests, declaring a `patch` bump for every workspace package whose `dependencies` or `optionalDependencies` were changed by the update and a `major` bump when its `peerDependencies` changed. For `pnpm update`, this is the same as passing [`--changeset`](../cli/update.md#--changeset), and `--no-changeset` overrides the setting for a single run.

#### update.githubActions

* Default: **false**
* Type: **Boolean**

When `true`, `pnpm update` and `pnpm outdated` also check the GitHub Actions referenced by the repository's workflow files. Same as passing [`--include-github-actions`](../cli/update.md#--include-github-actions). See [Updating GitHub Actions](../cli/update.md#updating-github-actions).

#### update.githubActionsServer

* Default: the `GITHUB_SERVER_URL` environment variable, falling back to **https://github.com**
* Type: **URL**

The base URL of the GitHub server that hosts the repositories of the GitHub Actions referenced by the workflow files (for example, a GitHub Enterprise Server). The URL must use the `https://` or `http://` protocol. Only use `http://` for a trusted server on a trusted network: the refs used to pin actions to commit hashes are fetched over this URL, and unencrypted traffic can be tampered with.

:::info

`updateConfig.ignoreDependencies` is the deprecated name of `update.ignoreDeps` and keeps working. When both are set, the `update` section takes precedence and a warning is printed.

:::

### supportedArchitectures

You can specify architectures for which you'd like to install optional dependencies, even if they don't match the architecture of the system running the install.

For example, the following configuration tells to install optional dependencies for Windows x64:

```yaml title="pnpm-workspace.yaml"
supportedArchitectures:
  os:
  - win32
  cpu:
  - x64
```

Whereas this configuration will install optional dependencies for Windows, macOS, and the architecture of the system currently running the install. It includes artifacts for both x64 and arm64 CPUs:

```yaml title="pnpm-workspace.yaml"
supportedArchitectures:
  os:
  - win32
  - darwin
  - current
  cpu:
  - x64
  - arm64
```

Additionally, `supportedArchitectures` also supports specifying the `libc` of the system.

:::note

Copying `node_modules` between platforms can cause native-module load errors,
such as `invalid ELF header` or `not a valid Win32 application`. For packages
that publish platform-specific optional dependencies, list the target operating
systems, CPUs, and C libraries in `supportedArchitectures` before installing.
The lockfile can contain separate entries for each platform variant.

This setting does not cross-compile native addons. If a package builds its addon
in an install script, install or rebuild it on the target platform.

:::

#### Platform lists

Added in: v12.5.0

Instead of the `os`, `cpu`, and `libc` mapping, list the exact platforms to prepare:

```yaml title="pnpm-workspace.yaml"
supportedArchitectures:
  - linux-x64
  - linux-x64-musl
  - darwin-arm64
  - win32-x64
```

Each entry is a platform tag: `<os>-<cpu>`, then for Linux `musl` when the platform uses musl, then the floors and ABI the platform has, such as `linux-x64-manylinux_2_28` (glibc 2.28), `darwin-arm64-macos_14_0`, `win32-x64-windows_10_0`, `linux-x64-napi8`, or `linux-x64-node127` (a Node.js ABI). `<os>` and `<cpu>` are Node.js names, so `freebsd-x64` and `linux-loong64` are platforms too. Linux entries without a C library mean glibc.

The spellings pnpm accepted before platform tags still work: `glibc` or `gnu` for the C library, other names of an architecture such as `amd64`, a `musllinux_<major>_<minor>` wheel baseline, and Rust target triples, so `x86_64-unknown-linux-gnu` is equivalent to `linux-x64`. `current` includes the platform running the install. Python resolves for the Linux, macOS, and Windows platforms of the list and reports the others.

The list prepares only the named platforms. The mapping form continues to work with its existing meaning. Python uses these targets together with [`python.versions`](../python.md#pythonversions) when locking for multiple environments.

#### Lockfile coverage and local downloads

Use separate lists when a shared lockfile needs to cover more platforms than each machine downloads:

```yaml title="pnpm-workspace.yaml"
supportedArchitectures:
  resolve: [darwin-arm64, linux-x64, win32-x64]
  fetch: [current]
  required: [darwin-arm64, linux-x64]
```

* `resolve` limits lockfile coverage for optional dependencies, Node.js, Bun, and Deno runtimes, aqua tools, and the optional dependencies of config dependencies. The pnpm version that `packageManager` pins keeps every platform, so it runs on any machine. pnpm can read package metadata to check platform constraints. It skips an incompatible optional dependency and its children. The list also selects the platforms for a Python lockfile.
* `fetch` selects which optional dependencies to install and which available aqua tool binaries to cache locally. It defaults to `[current]`. pnpm links the host's tool binary.
* `required` makes resolution fail if an aqua tool lacks a download for a listed platform. Optional dependencies stay optional.

You can omit any list. Without `resolve`, pnpm keeps its default resolution coverage. With `resolve`, each named `fetch` or `required` platform must appear in it. When `fetch` includes `current` or is omitted, the host must be covered by `resolve` to install or fetch. An entry for the host's system, CPU, and C library covers it, even if the entry adds a floor such as `manylinux_2_28` or `macos_14_0`. You can still run `pnpm install --lockfile-only` on a host outside that list. A `resolve` entry of `current` records the host in the lockfile. Use named platforms for coverage shared across machines. Changing only `fetch` works with a frozen lockfile.

### optional

* Default: **true**
* Type: **Boolean**

Set to `false` to skip optional dependencies during installation, including
transitive optional dependencies. Equivalent to
[`pnpm install --no-optional`](../cli/install.md#--no-optional).

### ignoredOptionalDependencies

:::note

Deprecated: use [`overrides`](#dependency-type-selectors) with `:optional` and `"-"` instead (for example, `"fsevents:optional": "-"` and `"@esbuild/*:optional": "-"`). `ignoredOptionalDependencies` continues to work for backward compatibility.

:::

If an optional dependency has its name included in this array, it will be skipped. For example:

```yaml title="pnpm-workspace.yaml"
ignoredOptionalDependencies:
- fsevents
- "@esbuild/*"
```

### forceIgnoresPlatform

Added in: v12.7.0

* Default: **false**
* Type: **Boolean**

When `true`, [`pnpm install --force`](../cli/install.md#--force) also installs
optional dependencies whose `os`, `cpu`, or `libc` do not match the host. When
`false`, `--force` refetches every package but still skips optional dependencies
built for other platforms.

pnpm v11 behaved as if this setting were `true`. To install optional
dependencies for other platforms on purpose, prefer
[`supportedArchitectures`](#supportedarchitectures).

### agePolicy

Use `agePolicy: 7d` to wait a week before installing a new release. To set exceptions or change how pnpm handles missing publication times, use a mapping.

```yaml
agePolicy:
  min: 7d
  onFail:
    noMatureVersion: error
    missingTime: warn
  exclude:
    - example-package
  unused: prune
```

* `min` accepts whole minutes or a whole number followed by `m`, `h`, `d`, or `w` for minutes, hours, days, or weeks. Set it to `0` to disable the check.
* `onFail: error` enforces both checks. `onFail: warn` allows both exceptions. To control them separately, set either or both fields under `onFail`.
  * [`noMatureVersion`](#minimumreleaseagestrict) applies when no version in the requested range is old enough. With `error`, an interactive install asks you to approve the younger release. If you decline or pnpm cannot prompt, resolution fails. With `warn`, pnpm can install a younger release without asking. The default is `error` when you set a minimum and `warn` otherwise.
  * [`missingTime`](#minimumreleaseageignoremissingtime) defaults to `warn`. pnpm warns and skips the age check for an undated release. Set it to `error` to require a publication time. You can [override this for one npm registry](../registries.md#missingtime).
* [`exclude`](#minimumreleaseageexclude) lists exempt packages or versions.
* [`unused`](#minimumreleaseageexcludeprune) accepts `ignore` (the default) or `prune` to remove unused exclusions from the workspace file.

Each option takes precedence over its corresponding `minimumReleaseAge` setting in the same file. If you use included files, keep both spellings of a setting in the same file.

Keep the flat settings until every contributor and CI job uses a pnpm version that supports `agePolicy`. Older versions can ignore the group, including exclusions pnpm adds to it. Before downgrading, move the policy and its current exclusions back to the flat settings. Replace `agePolicy` in any `include` lists with the corresponding flat setting names.

### minimumReleaseAge

* Default: **1440**
* Type: **number (minutes)**

To reduce the risk of installing compromised or defective packages, you can delay the installation of newly published versions. In most cases, malicious releases are discovered and removed from the registry within an hour.

`minimumReleaseAge` defines the minimum number of minutes that must pass after a version is published before pnpm will install it. This applies to **all dependencies**, including transitive ones. For Node.js in `devEngines.runtime`, pnpm counts the window from the end of the UTC release date because the Node.js mirror publishes only the day. It does not apply to a [config dependency](../config-dependencies.md) pinned with `version+integrity`.

For a crate that pnpm builds, for [`pnx crate:<name>`](../cli/pnx.md#running-an-executable-of-a-crate), [`pnpm add -g crate:<name>`](../global-packages.md#crates), or a [`crate:` development dependency](../tools.md#tools-built-from-crates), the check applies to the release of the crate, dated by the `pubtime` field of the Cargo index. The crates in its published `Cargo.lock` are not checked. Neither are the dependencies in `Cargo.toml` files, nor a crate release that `pnpm-lock.yaml` already pins. [`minimumReleaseAgeIgnoreMissingTime`](#minimumreleaseageignoremissingtime) decides what happens when the Cargo index does not date a release.

A [`minimumReleaseAgeExclude`](#minimumreleaseageexclude) entry exempts a crate only when it names the crate as `crate:<name>`, such as `crate:ripgrep` or `crate:ripgrep@14.1.1`. Under [`minimumReleaseAgeStrict`](#minimumreleaseagestrict), a crate with no release old enough fails the command. pnpm does not offer to add the exclusion.

For example, the following setting ensures that only packages released at least one day ago can be installed:

```yaml title="pnpm-workspace.yaml"
minimumReleaseAge: 1440
```

When the stable version tagged `latest` is too new, pnpm uses the newest stable version of the same major that is old enough. If that major has only prereleases that are old enough, the result depends on the project:

* A project that uses a stable version of the package gets the newest stable version from an earlier major. If no stable version is old enough, it gets the newest of those prereleases.
* A project that uses a prerelease of the package, or does not use the package yet, gets the newest of those prereleases.

A registry declared [`serverType: pnpr`](../registries.md#servertype) supports a `minimumReleaseAge` of at most 43200 minutes (30 days).

### minimumReleaseAgeExclude

* Default: **undefined**
* Type: **string[]**

If you set `minimumReleaseAge` but need certain dependencies to always install the newest version immediately, you can list them under `minimumReleaseAgeExclude`. The exclusion works by **package name** and applies to all versions of that package.

Example:

```yaml title="pnpm-workspace.yaml"
minimumReleaseAge: 1440
minimumReleaseAgeExclude:
- webpack
- react
```

In this case, all dependencies must be at least a day old, except `webpack` and `react`, which are installed immediately upon release.

To exempt a crate that pnpm builds, prefix its name with `crate:`, such as `crate:ripgrep`. An entry without the prefix does not apply to crates. A crate entry cannot be negated, as in `!crate:ripgrep`.

You may also use patterns. For instance, allow all packages from your org:

```yaml title="pnpm-workspace.yaml"
minimumReleaseAge: 1440
minimumReleaseAgeExclude:
- '@myorg/*'
```

An entry that starts with `!`, such as `!@myorg/risky`, takes a package back out of the names and patterns in the list. It cannot have versions and does not affect entries that do. Use it only next to a package name or pattern without versions. If the list has none, it exempts every package except the negated ones.

You may also exempt specific versions (or a list of specific versions using a disjunction with `||`). A versioned entry can use `*` or `?` after a literal scope, such as `@myorg/tool-*@1.2.3`. This exempts matching packages at that version, including packages added later. Exact versions ignore SemVer build metadata. For example, an exception for `1.0.0-rc.1+build.7` matches `1.0.0-rc.1`.

```yaml title="pnpm-workspace.yaml"
minimumReleaseAge: 1440
minimumReleaseAgeExclude:
- nx@21.6.5
- webpack@4.47.0 || 5.102.1
```

### minimumReleaseAgeExcludePrune

* Default: **false**
* Type: **Boolean**

When set to `true`, `pnpm install`, `pnpm add`, `pnpm update`, `pnpm remove`, and `pnpm dedupe` prune the entries of [`minimumReleaseAgeExclude`](#minimumreleaseageexclude) in `pnpm-workspace.yaml` that the freshly written lockfile no longer resolves: a version that is gone is dropped (an entry is removed once none of its versions remain), and an entry for a package that is no longer in the lockfile is removed too. Pruning keeps name patterns that contain `*` or `?` and negated patterns that start with `!`. If a list with a negated pattern would lose its last name or pattern, the names without versions stay too. Pruning also checks resolved configuration dependencies and their transitive dependencies.

Pruning also removes an exact version once it is older than [`minimumReleaseAge`](#minimumreleaseage), because it no longer needs an exception. pnpm keeps a version if it cannot determine the publication time. If you later raise `minimumReleaseAge`, you may need to add a removed version again. An install that is already up to date does not check for entries to prune.

An install with a frozen lockfile, which is the default in CI, does not remove versions because of their age. To do that in a scheduled CI job, run `pnpm install --no-frozen-lockfile`.

With [per-project lockfiles](../workspaces.md#sharedworkspacelockfile), a full workspace install checks every project's lockfile before pruning. A filtered install skips cleanup in that layout. Comments on the entries that are kept survive the rewrite.

### minimumReleaseAgeIgnoreMissingTime

* Default: **true**
* Type: **Boolean**

When `true`, pnpm skips the [`minimumReleaseAge`](#minimumreleaseage) check, with a warning, for a package whose registry metadata does not include the `time` field. Some private registries and mirrors omit it. If the `time` field dates only some versions, pnpm still checks the dated versions and skips the check only when it picks an undated one. Set to `false` to fail resolution in these cases instead of installing the package. For Node.js runtimes, the setting applies to each release whose mirror entry omits its date. For a crate that pnpm builds, set to `false`, pnpm skips each release whose Cargo index entry has no `pubtime` and picks a lower version that is dated. A release that `minimumReleaseAgeExclude` lists is not skipped. If every dated release is too new, strict mode fails, and non-strict mode uses the lowest version among them with a warning. Resolution fails if no release is dated or excluded. For `aqua:` tools whose versions have no publication time (such as repositories listed from GitHub tags), set to `false`, pnpm skips undated versions and fails resolution with `ERR_PNPM_MISSING_TIME` when no dated release matches.

```yaml title="pnpm-workspace.yaml"
minimumReleaseAgeIgnoreMissingTime: false
```

The setting also governs [`trustPolicy`](#trustpolicy), which reads the same publish dates: `trustPolicy: no-downgrade` skips a package the registry cannot date, with a warning, rather than failing the install with `ERR_PNPM_MISSING_TIME`.

The opt-in covers a registry that cannot date its releases, not a package a registry says it never published: during [lockfile verification](../supply-chain-security.md), a lockfile entry missing from a packument that does date every version it lists remains a hard failure.

### referenceTime

* Default: **undefined**
* Type: **String** (an RFC 3339 timestamp)

The reference time used to evaluate time-dependent settings. When unset, pnpm uses the current time. Currently, this applies to [`minimumReleaseAge`](#minimumreleaseage) and [`trustPolicyIgnoreAfter`](#trustpolicyignoreafter), during both resolution and [lockfile verification](../supply-chain-security.md).

A fixed reference time keeps these age thresholds unchanged between runs. It does not freeze registry metadata or affect timeouts, retries, or cache expiration.

Set it in `pnpm-workspace.yaml` or with the `PNPM_CONFIG_REFERENCE_TIME` environment variable. The global `config.yaml` does not apply it. In `pnpm-workspace.yaml`, a value that is not a timestamp, or is more than 10 minutes later than the current time, fails the command. From any other source, such a value is ignored with a warning. A job that advances the time should write one safely in the past, such as the start of the current day.

While a `minimumReleaseAge` cutoff, or a `trustPolicyIgnoreAfter` window under `trustPolicy: no-downgrade`, counts back from the setting, an install that uses [`pnprServer`](/pnpr/install-acceleration#enabling-it) resolves locally.

```yaml title="pnpm-workspace.yaml"
referenceTime: "2026-11-01T00:00:00Z"
```

### minimumReleaseAgeStrict

* Default: **true** if [`minimumReleaseAge`](#minimumreleaseage) is explicitly configured, **false** otherwise
* Type: **Boolean**

Controls how pnpm behaves when no version of a dependency satisfies the [`minimumReleaseAge`](#minimumreleaseage) constraint within the requested range. When `false`, pnpm falls back to a version that doesn't meet the `minimumReleaseAge` constraint so installation can still succeed. When `true`, pnpm fails resolution instead.

The default depends on whether you configured `minimumReleaseAge` yourself: if you set it explicitly (in `pnpm-workspace.yaml`, in the global `config.yaml`, through a `PNPM_CONFIG_*` variable, or on the command line), strict mode is on by default so the setting is enforced. The built-in default of `minimumReleaseAge` (1440 minutes) is non-strict for backward compatibility.

```yaml title="pnpm-workspace.yaml"
minimumReleaseAgeStrict: true
```

When resolving through a pnpr server, strict mode fails the request if no mature version matches. In non-strict mode, pnpm adds fallback versions selected by the server to `minimumReleaseAgeExclude` in `pnpm-workspace.yaml`.

### trustPolicy

* Default: **off**
* Type: **no-downgrade** | **off** | **Object**

Use `trustPolicy: no-downgrade` to check how packages were published. To set exceptions, use a mapping in `pnpm-workspace.yaml`.

```yaml
trustPolicy:
  mode: no-downgrade
  ignoreAfter: 30d
  exclude:
    - example-tool@1.2.3
  unused: prune
```

* `mode` accepts `no-downgrade` or `off`. Omitting it keeps the inherited mode, which defaults to `off`.
* [`ignoreAfter`](#trustpolicyignoreafter) skips the check for older releases. Use whole minutes or a whole number followed by `m`, `h`, `d`, or `w` for minutes, hours, days, or weeks. Omitting the window keeps the inherited cutoff. If no source sets a cutoff, pnpm checks releases of any age.
* [`exclude`](#trustpolicyexclude) lists exempt packages or versions.
* [`unused`](#trustpolicyunused) controls how pnpm handles unused exclusions.

Each field takes precedence over its corresponding flat setting in the same file. The flat settings `trustPolicyIgnoreAfter`, `trustPolicyExclude`, and `trustPolicyExcludePrune` are deprecated. Keep using them with the scalar mode until every contributor and CI job supports the mapping.

Before downgrading, convert the settings and their [include lists](../config-includes.md#delegation-and-ownership) together.

* Replace the mapping with the scalar mode, such as `trustPolicy: no-downgrade` or `trustPolicy: off`. If the mapping inherits the mode, omit the scalar to keep inheriting it.
* Move the exclusions to `trustPolicyExclude` and the time window to `trustPolicyIgnoreAfter` in minutes.
* Set `trustPolicyExcludePrune: true` for `unused: prune`. For `unused: ignore` or `unused: warn`, set `trustPolicyExcludePrune: false`, replacing any previous `true` value. Older versions can keep the list unchanged but cannot warn about unused entries.
* If an included file uses a list of delegated settings, add each flat key it defines to that list. For example, use `[trustPolicy, trustPolicyExclude]` for a file that sets the mode and exclusions. Keep each key in a single file.
* Before installing, run `pnpm config get trustPolicyExcludePrune` with the older version to verify the effective setting.

[`trustLockfile`](#trustlockfile) controls whether pnpm rechecks packages in an existing lockfile. It also affects checks outside the trust policy.

When set to `no-downgrade`, pnpm does not install a version whose trust level has decreased compared to previous releases. For example, a package was previously published by a trusted publisher but a newer version only has provenance or no trust evidence. For a range or a dist-tag, pnpm picks the next matching version that passes the check. If no matching version passes, or you request an exact version that does not, installation fails. This helps prevent installing potentially compromised versions. Trust checks are based solely on publish date, not semver. A package cannot be installed if any earlier-published version had stronger trust evidence. Prerelease versions are ignored when evaluating trust evidence for a non-prerelease install, so a trusted prerelease cannot block a stable release that lacks trust evidence.

The check also covers the pnpm version a project pins in `packageManager` or `devEngines.packageManager`. pnpm fails before it switches to that version or records it in the lockfile.

#### trustPolicy.unused

Set this option in `pnpm-workspace.yaml`. pnpm checks which exclusions still match packages and versions in the lockfile.

* `ignore` (default) keeps the list unchanged.
* `warn` reports exclusions with unused packages or versions and keeps the list unchanged. pnpm also checks up-to-date workspaces. With a lockfile per project, pnpm checks the combined packages after a full workspace install. If pnpm cannot read the data needed only for this check, it warns and continues.
* `prune` removes unused entries as described under [`trustPolicyExcludePrune`](#trustpolicyexcludeprune). If you change only `unused` and the workspace is up to date, pruning can wait until the next full install.

An `updateConfig` hook receives `trustPolicyExcludePrune: false` for both `warn` and `ignore`. To turn warnings off, return `trustPolicy: {unused: "ignore"}` from the hook. Returning a field with a `null` value resets it to its default. Omitted fields keep their values.

### trustPolicyExclude

* Default: **[]**
* Type: **string[]**

A list of package selectors that should be excluded from the trust policy check. This allows you to install specific packages or versions even if they don't satisfy the `trustPolicy` requirement. Versioned name patterns and entries that start with `!` follow the same rules as [minimumReleaseAgeExclude](#minimumreleaseageexclude). Exact versions ignore SemVer build metadata.

For example:

```yaml title="pnpm-workspace.yaml"
trustPolicy: no-downgrade
trustPolicyExclude:
  - 'chokidar@4.0.3'
  - 'webpack@4.47.0 || 5.102.1'
  - '@babel/core@7.28.5'
```

### trustPolicyIgnoreAfter

* Default: **undefined**
* Type: **number (minutes)**

Allows ignoring the trust policy check for packages published more than the specified number of minutes ago. This is useful when enabling strict trust policies, as it allows older versions of packages (which may lack a process for publishing with signatures or provenance) to be installed without manual exclusion, assuming they are safe due to their age.

### trustPolicyExcludePrune

Added in: v12.4.0

* Default: **false**
* Type: **Boolean**

When set to `true`, `pnpm install`, `pnpm add`, `pnpm update`, `pnpm remove`, and `pnpm dedupe` prune the entries of [`trustPolicyExclude`](#trustpolicyexclude) in `pnpm-workspace.yaml` that the freshly written lockfile no longer resolves: a version that is gone is dropped (an entry is removed once none of its versions remain), and an entry for a package that is no longer in the lockfile is removed too. Pruning keeps name patterns that contain `*` or `?` and negated patterns that start with `!`. If a list with a negated pattern would lose its last name or pattern, the names without versions stay too. Pruning also checks resolved configuration dependencies and their transitive dependencies.

When pruning removes the last exclusion, pnpm keeps an empty list in the workspace file. This keeps inherited exclusions inactive.

With [per-project lockfiles](../workspaces.md#sharedworkspacelockfile), a full workspace install checks every project's lockfile before pruning. A filtered install skips cleanup in that layout. Comments on the entries that are kept survive the rewrite.

### trustLockfile

* Default: **false**
* Type: **Boolean**

When `true`, `pnpm install` skips the supply-chain verification pass that re-applies [`minimumReleaseAge`](#minimumreleaseage), [`trustPolicy`](#trustpolicy), and [`blockExoticSubdeps`](#blockexoticsubdeps) to every entry in the loaded lockfile. The install treats the lockfile as already trusted.

Useful in environments where the lockfile is effectively part of the trusted base: closed-source projects where every commit comes from a trusted author. A poisoned lockfile (one a contributor authored under a weaker policy than CI enforces) can slip through, so leave this `false` whenever outside collaborators can edit the lockfile.

On large workspaces the verification pass holds per-package registry metadata in memory for the duration of the install; disabling it cuts memory usage at the cost of the supply-chain check. Most projects with the default `frozenLockfile` CI workflow do not need to set this.

### blockExoticSubdeps

* Default: **true**
* Type: **Boolean**

When set to `true`, only direct dependencies (those listed in your root `package.json`) may use exotic sources (like git repositories or direct tarball URLs). All transitive dependencies must be resolved from a trusted source, such as the configured registry, workspace packages, or trusted GitHub repositories (node, bun, deno). Non-local packages cannot resolve host filesystem paths (`file:` or `link:`) outside their own package archive unless rewritten by workspace `overrides`, `packageExtensions`, or `.pnpmfile.cjs`.

This setting helps secure the dependency supply chain by preventing transitive dependencies from pulling in code from untrusted locations.

Exotic sources include:
* Git repositories (`git+ssh://...`)
* Direct URL links to tarballs (`https://.../package.tgz`)

A pnpr server does not fetch exotic subdependencies. With [`pnprServer`](#pnprserver) set and `blockExoticSubdeps: false`, pnpm resolves locally.

### registries

* Default: **undefined**
* Type: **Record&lt;string, RegistryDeclaration&gt;** or **Record&lt;string, string&gt;**

Declares the registries the project installs from. Each registry is declared once, keyed by its URL, with everything pnpm knows about it in the entry: the `scopes` routed to it, the bare-specifier `prefix` it answers to, how the server lays out tarball URLs (`serverType`, `supportsTimeField`), and how many requests pnpm keeps in flight to it (`networkConcurrency`). The full description of each field is on the dedicated [Registries](../registries.md) page.

```yaml title="pnpm-workspace.yaml"
registries:
  https://npm.corp.example.com/:
    serverType: artifactory
    scopes: ["@my-org", "@internal"]
    prefix: work
```

The older shape, mapping scopes to URLs, is still accepted. The `default` key sets the main registry (equivalent to the `registry` `.npmrc` setting), and scoped keys configure registries for specific package scopes:

```yaml title="pnpm-workspace.yaml"
registries:
  default: https://registry.npmjs.org/
  "@my-org": https://private.example.com/
  "@internal": https://nexus.corp.com/
```

The two shapes cannot be mixed in one map.

pnpm normalizes `https://registry.npmjs.com/` to `https://registry.npmjs.org/`. Credentials configured for either hostname at the registry root apply to the canonical registry. HTTP URLs, custom ports, and registry subpaths are unchanged.

For URL-scoped environment credentials, an explicit `registry.npmjs.org` entry takes precedence over a `registry.npmjs.com` entry.

This setting may also be defined in the [global configuration file](../configuring.md#global-configuration) (`config.yaml`), which is useful for registries that should apply to every project on the machine rather than to a single repository. Ecosystem indexes, routes (`scopes` and `prefix`), and `networkConcurrency` are read from there; `serverType` and `supportsTimeField` shape the lockfile, so they are read only from `pnpm-workspace.yaml`. See [where the setting may live](../registries.md#where-the-setting-may-live).

### namedRegistries

* Default: **undefined**
* Type: **Record&lt;string, string&gt;**

:::note

Deprecated: declare a `prefix` in [`registries`](#registries) instead. See the [Registries](../registries.md) page. `namedRegistries` is still read, but only for prefixes that `registries` does not declare; when both settings declare prefixes, pnpm warns. Everything below about aliases (the built-in ones, reserved names, and the lockfile keys) applies to `prefix`-declared aliases the same way.

:::

Defines named registry aliases that can be used as a prefix when installing packages, in the style of [vlt's named-registry aliases](https://docs.vlt.sh/cli/registries). For example, with the following configuration:

```yaml title="pnpm-workspace.yaml"
namedRegistries:
  gh: https://npm.pkg.github.example.com/
  work: https://npm.work.example.com/
```

`pnpm add work:@corp/lib@^2.0.0` resolves `@corp/lib@^2.0.0` against `https://npm.work.example.com/`.

Authentication is picked up from the existing per-URL `.npmrc` entries (e.g. `//npm.pkg.github.com/:_authToken=...`), so no separate auth mechanism is required.

This setting may also be defined in the [global configuration file](../configuring.md#global-configuration) (`config.yaml`), so an alias like `work:` can be shared across every project on the machine.

#### Built-in aliases

Two aliases work without any configuration:

| Alias    | Registry                      | Notes                                                                                                                                         |
|----------|-------------------------------|-----------------------------------------------------------------------------------------------------------------------------------------------|
| `gh:`    | `https://npm.pkg.github.com/` | The [GitHub Packages npm registry](https://docs.github.com/en/packages/working-with-a-github-packages-registry/working-with-the-npm-registry). |
| `npmjs:` | `https://registry.npmjs.org/` | The public npm registry.                                                                                                                      |

Entries you define under `namedRegistries` are merged on top of these, so either one can be overridden. GitHub Enterprise Server users point `gh` at their own host, and an organization that mirrors or proxies npmjs should point `npmjs` at the mirror:

```yaml title="pnpm-workspace.yaml"
namedRegistries:
  gh: https://npm.pkg.github.example.com/
  npmjs: https://npm.internal.example.com/
```

`npmjs:` pins a dependency to the public registry even when the default [`registry`](#registries) points somewhere else, such as an internal proxy:

```json title="package.json"
{
  "dependencies": {
    "left-pad": "npmjs:^1.3.0"
  }
}
```

The `npm:` prefix cannot do this. It is the [alias protocol](../aliases.md) (`npm:<name>@<range>`) and resolves through whatever `registry` points at.

The built-in URLs are also the prefixes that a tarball URL recorded in the lockfile is matched against when pnpm verifies a package. If you proxy npmjs and do not override the alias, an entry whose tarball URL is on `registry.npmjs.org` is verified against the public registry rather than against your mirror. This only affects lockfiles that record such a URL (a canonical URL for your configured registry is omitted from the lockfile), and only when a tarball-URL, [`minimumReleaseAge`](#minimumreleaseage), or [`trustPolicy`](#trustpolicy) check runs.

#### Reserved alias names

An alias that shadows a reserved dependency specifier prefix (`file`, `link`, `workspace`, `runtime`, `npm`, `jsr`, `git`, `github`, `gitlab`, `bitbucket`, `catalog`, `custom`, `http`, `https`, `ssh`) is rejected with `ERR_PNPM_RESERVED_NAMED_REGISTRY_NAME`. Since v12.5.0, `pkg` is also reserved, regardless of case, for Package URLs. Since v12.13.0, `tool` is reserved for [provisioned tools](../tools.md#provisioned-tools). An alias must also start with a letter and contain only letters, digits, `.`, `_`, and `-`.

#### Named registries in the lockfile

A package resolved from a named registry is recorded in `pnpm-lock.yaml` under a registry-qualified key, `<name>@<registryName>:<version>`:

```yaml title="pnpm-lock.yaml"
packages:
  foo@work:1.0.0:
    resolution: {integrity: sha512-...}
```

Keyed by `name@version` alone, the same name and version served by two registries would collapse onto a single entry, and whichever resolved first would decide the tarball that every consumer got. That is a package-substitution risk: a package you expect from your private registry could be installed from another registry that publishes the same name and version, with nothing in the lockfile to reveal it. Registry-qualified keys give each registry its own entry and pin which one a dependency came from.

The lockfile format version is unchanged, and qualified keys appear only for packages resolved from a named registry, including the built-in `gh:` and `npmjs:` aliases, which need no `namedRegistries` entry. Most packages from the default registry keep plain keys, as described below. A project that declares no prefix and installs nothing through an alias sees no difference, and older pnpm versions keep reading the file.

The key names the registry a package resolved from, not the way its dependency was written. A registry that declares a prefix, through `prefix` in [`registries`](#registries) or through `namedRegistries`, keys every package resolved from it with that prefix: one written as `work:^1.0.0` and one written as a plain range whose scope `registries` routes to that URL. A plain range and a prefixed specifier that reach one registry therefore share one `packages:` entry and one copy in `node_modules/.pnpm`, so a published package that depends on `@work/util` by a plain range shares the copy your project installs through `work:`. The built-in `gh:` and `npmjs:` aliases qualify only the specifiers that spell them, unless you declare that prefix yourself. The same name and version served by two registries still get two entries.

Packages from the default registry, the one the `registry` setting names, keep plain keys. That includes packages installed through a prefix that points at the default registry, such as `npmjs` pointed at the npm mirror your `registry` setting uses. A plain range and such a prefixed specifier share the plain entry. The exception is a package whose scope `registries` routes to another registry: `npmjs:@work/util` is keyed `@work/util@npmjs:<version>` when `@work` routes elsewhere.

When several prefixes declare one registry, its packages are keyed by the lexicographically smallest prefix, so `work:^1.0.0` and `zeta:^1.0.0` pointing at one URL record `foo@work:1.0.0`. The specifier in `package.json` is left as written.

:::caution

If any dependency is installed through an alias, your first non-frozen install on v11.20.0 or newer re-keys those entries, which shows up as a lockfile diff. Commit it. That diff is the fix being applied. Review it too: an entry that moves to a registry you did not expect is worth investigating.

The same applies when a scope you route reaches a registry that also declares a prefix: the next `pnpm install` moves the scope-routed entries under the prefix and merges them with the prefixed ones. A frozen install keeps installing the lockfile as recorded.

Have everyone working on the project move to v11.20.0 or newer first. An older pnpm reads the re-keyed lockfile fine, and frozen installs are unaffected, but it does not produce registry-qualified keys itself: any install that updates the lockfile writes those entries back to the old shape, and the next install on a current pnpm re-qualifies them. The lockfile then flips back and forth, and while it is in the old shape the project is exposed again. Because the lockfile format version is deliberately unchanged, pnpm cannot detect this and warn you.

There is no setting to keep the old behavior. The old shape is the vulnerability.

:::

A plain key records no registry, so pnpm remembers in the workspace state (`node_modules/.pnpm-workspace-state-v1.json`) which registry each scope routed to when it last resolved the lockfile. When you route a scope to another registry, the next `pnpm install` resolves that scope's packages and their dependencies again from the new registry, at the locked versions it serves, and picks another version in range for a locked version it does not serve. A frozen install keeps installing the lockfile as recorded. Without that record, as in a fresh clone, pnpm reads the plain keys as resolved from the registries configured now. Only scope routes are tracked this way: changing the default registry, which is routinely a switch between mirrors, does not resolve anything again.

Every non-built-in alias that the lockfile references must stay declared, through `prefix` in [`registries`](#registries) or through `namedRegistries`. Reading an entry whose alias is gone fails with `ERR_PNPM_MISSING_NAMED_REGISTRY` rather than falling back to the default registry, since that would fetch a different package. Renaming an alias re-resolves the packages that used it.

Tarball URLs that follow the standard registry layout are not written to the lockfile for named-registry packages; they are recomputed from the alias's declared URL on demand.

### pnprServer

* Default: **null**
* Type: **String**

URL of a [pnpr](/pnpr) server. See [Install acceleration](/pnpr/install-acceleration).

When set, `pnpm install` offloads dependency resolution to the remote pnpr server. pnpm sends its workspace manifests and registry configuration to the server, and the server resolves the dependency graph against those registries, streaming back resolved package metadata frames as it walks the graph so pnpm can download tarballs in parallel. Once resolution finishes, the server returns the complete lockfile and pnpm links `node_modules` locally.

Public packages are fetched directly from their respective registries in parallel. Private packages configured through pnpr are fetched from its registry endpoint using server-side upstream credentials; client upstream registry credentials are not sent to the pnpr server.

```yaml title="pnpm-workspace.yaml"
pnprServer: https://pnpr.example.com/
```

This can also be configured via the `--config.pnprServer=<url>` command-line option or the `PNPM_CONFIG_PNPR_SERVER` environment variable.

If the server refuses a setting the install uses, or cannot return the lockfile format pnpm reads, pnpm prints a warning and resolves locally.

When `pnprServer` is set, authentication headers configured for the pnpr server URL in `.npmrc` (for example, `//pnpr.example.com/:_authToken=...`) authenticate requests to the server over HTTPS or loopback HTTP.

When remote resolution fails, pnpm reports the server's `ERR_PNPR_` error code and reason.

### autoDedupe

Added in: v12.6.0

* Default: **false**
* Type: **Boolean**

When set to `true`, `pnpm install` and `pnpm add` deduplicate compatible dependency versions during installation. If a dependency appears at multiple versions and one version satisfies every range in the workspace, pnpm picks that version for all of them.

When set to `false`, each project's dependencies resolve from its own ranges. For example, a project with `ajv: "*"` gets the latest Ajv even if another project depends on `ajv@^6`. Packages that a project lists in `peerDependencies` still follow the versions other projects use. Run [`pnpm dedupe`](../cli/dedupe.md) to make both projects use one version. Set `autoDedupe: true` if you check the lockfile with `pnpm dedupe --check`.

Deduplication covers the whole workspace. A filtered command such as `pnpm --filter <project> add` can also change the lockfile entries of projects outside the filter. Those projects get the deduplicated versions linked on the next `pnpm install`.

```yaml title="pnpm-workspace.yaml"
autoDedupe: true
```

Frozen installs (`--frozen-lockfile`) leave the lockfile unchanged. Deduplication only runs when the lockfile is being written.

To let installs on other machines reuse a deduplicated lockfile, set [`lockfile.includeResolutionSettings`](./store.md#lockfileincluderesolutionsettings).

`pnpm install --lockfile-only` skips resolution when nothing changed since a deduplicating `pnpm install --lockfile-only` wrote the lockfile. Such an install keeps the lockfile even if versions were published since then, or if only a setting such as `resolutionMode` changed. Run [`pnpm dedupe`](../cli/dedupe.md) to apply such a change.
