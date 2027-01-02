---
id: package_json
title: package.json
---

The manifest file of a package. It contains all the package's metadata,
including dependencies, title, author, et cetera. This is a standard preserved
across all major Node.js package managers, including pnpm.

In addition to the traditional `package.json` format, pnpm also supports `package.json5` (in [JSON5] format) and `package.yaml` (in [YAML] format).

[JSON5]: https://json5.org/
[YAML]: https://yaml.org/

:::note

pnpm does not read settings from the `pnpm` field of `package.json`. Define settings in `pnpm-workspace.yaml` instead. See [Configuring](./configuring.md).

:::

## bin

The `bin` field maps command names to files inside the package. pnpm normalizes
backslash separators to `/` and parent directory segments at the package root. For example,
`../dist/cli.js` resolves to `dist/cli.js` inside the package.

## engines

You can specify the version of Node and pnpm that your software works on:

```json title="package.json"
{
    "engines": {
        "node": ">=10",
        "pnpm": ">=3"
    }
}
```

If the project's `engines.pnpm` does not accept the running pnpm version,
the install fails.

With [`engineStrict`](./settings/cli.md#enginestrict) enabled, an incompatible
`engines.node` in the project or in a dependency fails the install. Optional
dependencies are exempt. With it disabled, an incompatible `engines.node` in
the project prints a warning. The required dependencies with an incompatible
`engines.node` are listed at the end of the install output.

In a workspace, these checks apply to every workspace project, even when
`pnpm add` or `pnpm remove` changes only one of them. `pnpm run -r`,
`pnpm exec -r`, `pnpm pack -r`, `pnpm publish -r`, and `pnpm version -r`
run them too, before running anything. A project whose `os`, `cpu`, or
`libc` excludes the current platform prints a warning.
`pnpm version -r --dry-run` runs no scripts and skips all of these checks.

A project's `engines.node` is checked against the first of these that applies:

1. The [`nodeVersion`](./settings/cli.md#nodeversion) setting, when it is set.
1. The Node.js runtime linked for the project from `dependencies` or
   `devDependencies`. A production install does not include a runtime from
   `devDependencies`.
1. The root project's runtime pin.
1. The system Node.js.

When a lockfile records the linked runtime, pnpm checks its resolved version.
Before resolution, pnpm uses the declared runtime version or the lowest
version allowed by its range.

`--no-runtime` skips the two runtime pins.

## engines.runtime

Specifies the Node.js runtime required by a dependency. When declared, pnpm will automatically install the specified Node.js version.

```json title="package.json"
{
  "engines": {
    "runtime": {
      "name": "node",
      "version": "^24.11.0",
      "onFail": "download"
    }
  }
}
```

When a package declares a runtime:

1. **For CLI apps**: pnpm binds the CLI to the required Node.js version, ensuring it uses the correct runtime regardless of the globally installed Node.js instance.
2. **For packages with `postinstall` scripts**: The script executes using the specified Node.js version.

This is particularly useful for dependencies that require specific Node.js versions to function correctly.

## devEngines.runtime

Allows to specify one or more JavaScript runtime engines used by the project. Supported runtimes are Node.js, Deno, and Bun.

For instance, here is how to add `node@^24.4.0` to your dependencies:

```json title="package.json"
{
  "devEngines": {
    "runtime": {
      "name": "node",
      "version": "^24.4.0",
      "onFail": "download"
    }
  }
}
```

You can also add multiple runtimes to the same `package.json`:

```json title="package.json"
{
  "devEngines": {
    "runtime": [
      {
        "name": "node",
        "version": "^24.4.0",
        "onFail": "download"
      },
      {
        "name": "deno",
        "version": "^2.4.3",
        "onFail": "download"
      }
    ]
  }
}
```

How it works:

1. `pnpm install` resolves your specified range to the latest matching runtime version.
1. The exact version (and checksum) is saved in the lockfile.
1. Scripts use the local runtime, ensuring consistency across environments.

To override the declared `onFail` behavior without editing the manifest, use the [`runtimeOnFail`](./settings/cli.md#runtimeonfail) setting.

Since v12.0.0-rc.2, a bare `node` (or `deno`/`bun`) run from inside the project also follows this pin, not just scripts. This can be turned off with the [`globalShims`](./settings/other.md#globalshims) setting, or skipped for a single command with `PNPM_SHIM_BYPASS=1`. See [project-aware global bins](./global-packages.md#project-aware-global-bins).

## packageManager

Names the project's package manager and its exact version:

```json title="package.json"
{
  "packageManager": "pnpm@12.0.0"
}
```

When a command runs with a different pnpm version, pnpm switches to the pinned
one, as set by [`pmOnFail`](./settings/cli.md#pmonfail). To allow a range of
versions, use [`devEngines.packageManager`](#devenginespackagemanager). See
[Package managers](./package-managers.md#declaring-the-package-manager-of-a-project)
for other package managers.

## devEngines.packageManager

Allows specifying the pnpm version via `devEngines.packageManager` in `package.json`. Unlike the `packageManager` field, this supports version ranges. The resolved version is stored in `pnpm-lock.yaml` under `packageManagerDependencies` and reused if it still satisfies the range.

When the lockfile records no version yet, pnpm records the running pnpm if it satisfies the range and was published at least [`minimumReleaseAge`](./settings/dependency-resolution.md#minimumreleaseage) ago. Otherwise pnpm records the newest version in the range that is old enough. If no version in the range is old enough, pnpm records the running pnpm.

```json title="package.json"
{
  "devEngines": {
    "packageManager": {
      "name": "pnpm",
      "version": ">=12.0.0 <13.0.0",
      "onFail": "download"
    }
  }
}
```

:::note

When pnpm 12 is declared via the legacy `packageManager` field and [`pmOnFail`](./settings/cli.md#pmonfail) is not set to `ignore`, its resolution info is written to `pnpm-lock.yaml`. The lockfile then gains a leading [boot document](./lockfile.md).

:::

Since v12.0.0-rc.6, the field can also name [another package manager](./package-managers.md) (`npm`, `yarn` or `bun`), which is what `pnpm add npm@11` writes. For those, nothing is recorded in `pnpm-lock.yaml`: `packageManagerDependencies` holds pnpm's own pin, and another package manager is pinned in an environment lockfile of its own under the pnpm home.

To override the `onFail` behavior without editing the manifest, see the [`pmOnFail`](./settings/cli.md#pmonfail) setting.

## dependenciesMeta

Additional meta information used for dependencies declared inside `dependencies`, `optionalDependencies`, and `devDependencies`.

### dependenciesMeta.*.injected

pnpm ignores this field when [`workspace.symlinkLocalDeps`](./workspaces.md#workspacesymlinklocaldeps) is set. That setting applies to every workspace dependency, so you do not have to mark them one by one.

If this is set to `true` for a dependency that is a local workspace package, that package will be installed by creating a hard linked copy in the virtual store (`node_modules/.pnpm`).

If this is set to `false` or not set, then the dependency will instead be installed by creating a `node_modules` symlink that points to the package's source directory in the workspace. This is the default, as it is faster and ensures that any modifications to the dependency will be immediately visible to its consumers.

For example, suppose the following `package.json` is a local workspace package:

```json title="package.json"
{
  "name": "card",
  "dependencies": {
    "button": "workspace:1.0.0"
  }
}
```

The `button` dependency will normally be installed by creating a symlink in the `node_modules` directory of `card`, pointing to the development directory for `button`.

But what if `button` specifies `react` in its `peerDependencies`? If all projects in the monorepo use the same version of `react`, then there is no problem. But what if `button` is required by `card` that uses `react@16` and `form` that uses `react@17`? Normally you'd have to choose a single version of `react` and specify it using `devDependencies` of `button`. Symlinking does not provide a way for the `react` peer dependency to be satisfied differently by different consumers such as `card` and `form`.

The `injected` field solves this problem by installing a hard linked copies of `button` in the virtual store. To accomplish this, the `package.json` of `card` could be configured as follows:

```json title="package.json"
{
  "name": "card",
  "dependencies": {
    "button": "workspace:1.0.0",
    "react": "16"
  },
  "dependenciesMeta": {
    "button": {
      "injected": true
    }
  }
}
```

Whereas the `package.json` of `form` could be configured as follows:

```json title="package.json"
{
  "name": "form",
  "dependencies": {
    "button": "workspace:1.0.0",
    "react": "17"
  },
  "dependenciesMeta": {
    "button": {
      "injected": true
    }
  }
}
```

With these changes, we say that `button` is an "injected dependency" of `card` and `form`.  When `button` imports `react`, it will resolve to `react@16` in the context of `card`, but resolve to `react@17` in the context of `form`.

Because injected dependencies produce copies of their workspace source directory, these copies must be updated somehow whenever the code is modified; otherwise, the new state will not be reflected for consumers. When building multiple projects with a command such as `pnpm --recursive run build`, this update must occur after each injected package is rebuilt but before its consumers are rebuilt. For simple use cases, it can be accomplished by invoking `pnpm install` again, perhaps using a `package.json` lifecycle script such as `"prepare": "pnpm run build"` to rebuild that one project. The [`syncInjectedDepsAfterScripts`](./workspaces.md#syncinjecteddepsafterscripts) setting refreshes the injected copies after the listed scripts run, and while they run. Third party tools such as [pnpm-sync](https://www.npmjs.com/package/pnpm-sync-lib) and [pnpm-sync-dependencies-meta-injected](https://www.npmjs.com/package/pnpm-sync-dependencies-meta-injected) also update injected dependencies, with watch mode support.

### dependenciesMeta.*.optional

Added in: v12.29.0

If this is set to `true`, pnpm skips the dependency when it cannot be installed on the current platform, as it would skip an entry of `optionalDependencies`. The dependency stays in the group that declares it, so a dependency in `devDependencies` is still left out by `pnpm install --prod` and is not installed for the consumers of a published package.

Use it for [tools](./tools.md#tools-from-their-publishers), which can only be development dependencies:

```json title="package.json"
{
  "devDependencies": {
    "cargo-udeps": "gh-release:est31/cargo-udeps@0.1.61"
  },
  "dependenciesMeta": {
    "cargo-udeps": {
      "optional": true
    }
  }
}
```

On a platform that the tool has no download for, `pnpm install` leaves `cargo-udeps` out and succeeds.

`pnpm install` fails when it cannot resolve the dependency, for example because the registry has no such package or version. The same holds for an entry of `optionalDependencies`.

The setting applies to the direct dependencies of the project that declares it.


### dependenciesMeta.*.tool

`true` marks an entry of `devDependencies` as a [tool](./tools.md#npm-packages-as-tools). pnpm links only the tool's commands into the project, and installs the tool and its dependencies apart from the project's other dependencies. `pnpm add` sets it on every tool it adds. A `crate:`, `aqua:`, or `gh-release:` entry is a tool without it.

```json title="package.json"
{
  "devDependencies": {
    "turbo": "^2.3.0"
  },
  "dependenciesMeta": {
    "turbo": {
      "tool": true
    }
  }
}
```

## peerDependencies

Peer dependency values are normally semver ranges (`^1.0.0`), or a [`workspace:`](./workspaces.md#workspace-protocol-workspace) or [`catalog:`](./catalogs.md) specifier.

A peer dependency may also be declared with a specifier that carries a scheme:

```json title="package.json"
{
  "peerDependencies": {
    "lib-a": "work:5.x.x",
    "lib-b": "npm:other-lib@^5",
    "lib-c": "file:../lib-c",
    "lib-d": "git+https://example.com/lib-d.git"
  }
}
```

Accepted forms are a [named-registry](./settings/dependency-resolution.md#namedregistries) spec (`<registry>:<version>`), an `npm:` alias, and a `file:`, git, or URL spec.

Such a specifier is matched against the semver range it carries: `work:5.x.x` is checked as `5.x.x` and `npm:other-lib@^5` as `^5`. A specifier that carries no version, such as `file:../lib-c`, is matched against `*`, so any version satisfies it. Meanwhile the original specifier is what selects the package when [`autoInstallPeers`](./settings/peer-dependencies.md#autoinstallpeers) installs a missing peer, so the peer is fetched from the aliased name, registry, or source you named.

Bare `name@version` values are still rejected with `ERR_PNPM_INVALID_PEER_DEPENDENCY_SPECIFICATION`, as they are almost always a mistake:

```json title="package.json"
{
  "peerDependencies": {
    "lib-a": "lib-a@1.2.3"
  }
}
```

## peerDependenciesMeta

This field lists some extra information related to the dependencies listed in
the `peerDependencies` field.

### peerDependenciesMeta.*.optional

If this is set to true, the selected peer dependency will be marked as optional
by the package manager. Therefore, the consumer omitting it will no longer be
reported as an error.

For example:
```json title="package.json"
{
    "peerDependencies": {
        "foo": "1"
    },
    "peerDependenciesMeta": {
        "foo": {
            "optional": true
        },
        "bar": {
            "optional": true
        }
    }
}
```

Even though `bar` was not specified in `peerDependencies`, it is
marked as optional. pnpm will therefore assume that any version of bar is fine.
A missing `foo` causes no warning either, but an installed `foo` whose version
does not satisfy `1` still produces a peer dependency warning.

## publishConfig

This field carries settings that change how a package is published:
[`registry`](#publishconfigregistry), [`access`](#publishconfigaccess),
[`directory`](#publishconfigdirectory),
[`linkDirectory`](#publishconfiglinkdirectory),
[`executableFiles`](#publishconfigexecutablefiles), and
[`@<scope>:registry`](#publishconfigregistry). These are preserved in the
published `package.json`.

Additionally, `publishConfig` can be used to override several other fields in the
manifest before the package is packed. The following fields may be overridden:

* [`bin`](https://github.com/stereobooster/package.json#bin)
* [`main`](https://github.com/stereobooster/package.json#main)
* [`exports`](https://nodejs.org/api/esm.html#esm_package_exports)
* [`types` or `typings`](https://github.com/stereobooster/package.json#types)
* [`module`](https://github.com/stereobooster/package.json#module)
* [`browser`](https://github.com/stereobooster/package.json#browser)
* [`esnext`](https://github.com/stereobooster/package.json#esnext)
* [`es2015`](https://github.com/stereobooster/package.json#es2015)
* [`unpkg`](https://github.com/stereobooster/package.json#unpkg-1)
* [`umd:main`](https://github.com/stereobooster/package.json#microbundle)
* [`typesVersions`](https://www.typescriptlang.org/docs/handbook/declaration-files/publishing.html#version-selection-with-typesversions)
* cpu
* os
* `engines`
* [`name`](#publishconfigname)

To override a field, add the publish version of the field to `publishConfig`.

For instance, the following `package.json`:

```json title="package.json"
{
    "name": "foo",
    "version": "1.0.0",
    "main": "src/index.ts",
    "publishConfig": {
        "main": "lib/index.js",
        "typings": "lib/index.d.ts"
    }
}
```

Will be published as:

```json title="package.json"
{
    "name": "foo",
    "version": "1.0.0",
    "main": "lib/index.js",
    "typings": "lib/index.d.ts"
}
```

### publishConfig.registry

The registry this package publishes to. It overrides the `registry` setting, any
scope route in [`registries`](./settings/dependency-resolution.md#registries),
and `pnpm publish --registry`.

```json title="package.json"
{
  "name": "foo",
  "version": "1.0.0",
  "publishConfig": {
    "registry": "https://registry.npmjs.org/"
  }
}
```

Only the URL belongs here. pnpm matches it against the auth settings in
[`.npmrc`](./npmrc.md), so the example above publishes with
`//registry.npmjs.org/:_authToken=...`.

Each package in a `pnpm publish -r` run goes to its own target registry, so one
command can release a workspace to several registries.
[`--batch`](./cli/publish.md#--batch) then sends one request per registry.

Since v12.7.0, a scoped package can also set its registry under the
`@<scope>:registry` key. For a package in that scope, it takes precedence over
`publishConfig.registry` and over the registry set for the scope in `.npmrc`:

```json title="package.json"
{
  "name": "@acme/foo",
  "version": "1.0.0",
  "publishConfig": {
    "@acme:registry": "https://npm.acme.example/"
  }
}
```

### publishConfig.access

Tells the registry whether the published package should be `public` or
`restricted`. Same as
[`pnpm publish --access`](./cli/publish.md#--access-publicrestricted).

Left unset, pnpm sends no access level, so the registry applies its own default
and the level of an already published package is left alone. Unscoped packages
cannot be `restricted`.

```json title="package.json"
{
  "name": "@acme/foo",
  "version": "1.0.0",
  "publishConfig": {
    "access": "public"
  }
}
```

### publishConfig.name

Publishes the package under a different name than the one its manifest carries in the workspace. This is for a project whose published name is already taken by a sibling project, which otherwise has to be renamed by a build step just before publishing.

```json title="package.json"
{
  "name": "foo-v2",
  "version": "2.0.0",
  "publishConfig": {
    "name": "foo"
  }
}
```

In a packed dependent, a shorthand such as `workspace:^` or a relative path such as `workspace:../foo-v2` uses the dependency's published name. Dependents, `pnpm-lock.yaml`, and release tooling keep addressing the project by its manifest name. The new name reaches the packed manifest, the tarball filename, and everything that addresses the package at the registry: the already-published check of `pnpm publish -r`, its registry selection, and the release-planning probes of `pnpm change status` and `pnpm version -r`.

### publishConfig.executableFiles

By default, for portability reasons, no files except those listed in the bin field will be marked as executable in the resulting package archive. The `executableFiles` field lets you declare additional files that must have the executable flag (+x) set even if they aren't directly accessible through the bin field.

```json title="package.json"
{
  "publishConfig": {
    "executableFiles": [
      "./dist/shim.js"
    ]
  }
}
```

### publishConfig.directory

You also can use the field `publishConfig.directory` to customize the published subdirectory relative to the current `package.json`.

It is expected to have a modified version of the current package in the specified directory (usually using third party build tools).

> In this example the `"dist"` folder must contain a `package.json`

```json title="package.json"
{
  "name": "foo",
  "version": "1.0.0",
  "publishConfig": {
    "directory": "dist"
  }
}
```

The directory can be outside the package if it is inside the workspace. For example, a package in `packages/foo` can publish from a shared output directory at the workspace root:

```json title="packages/foo/package.json"
{
  "name": "foo",
  "version": "1.0.0",
  "publishConfig": {
    "directory": "../../dist/packages/foo",
    "linkDirectory": false
  }
}
```

An absolute path, or a path that leads outside the workspace, fails with `ERR_PNPM_INVALID_PUBLISH_DIRECTORY`. Outside a workspace, the directory must be inside the package.

### publishConfig.linkDirectory

* Default: **true**
* Type: **Boolean**

When set to `true`, the project will be symlinked from the `publishConfig.directory` location during local development.

For example:

```json title="package.json"
{
  "name": "foo",
  "version": "1.0.0",
  "publishConfig": {
    "directory": "dist",
    "linkDirectory": true
  }
}
```
