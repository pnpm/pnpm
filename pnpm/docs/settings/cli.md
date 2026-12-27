---
id: cli
title: "CLI & Node.js Settings"
sidebar_label: "CLI & Node.js"
---

## CLI Settings

### [no-]color

* Default: **auto**
* Type: **auto**, **always**, **never**

Controls colors in the output.

* **auto** - output uses colors when the standard output is a terminal or TTY.
* **always** - ignore the difference between terminals and pipes. You'll rarely
  want this; in most scenarios, if you want color codes in your redirected
  output, you can instead pass a `--color` flag to the pnpm command to force it
  to use color codes. The default setting is almost always what you'll want.
* **never** - turns off colors. This is the setting used by `--no-color`.

### progress

Added in: v12.6.0

* Default: **true**
* Type: **Boolean**

Controls whether dependency and download progress lines are printed during installation. When set to `false` (or `--no-progress` is passed), progress output is suppressed. Warnings, lifecycle script output, and the dependency summary are still printed.

### loglevel

* Default: **info**
* Type: **debug**, **info**, **warn**, **error**, **silent**

Any logs at or higher than the given level will be shown.
You can instead pass `--silent` to turn off all output logs.

### reporter

Selects the log reporter. See [`--reporter`](../cli/install.md#--reportername)
for the available reporters and terminal-dependent defaults.

### useBetaCli

* Default: **false**
* Type: **Boolean**

Experimental option that enables beta features of the CLI. This means that you
may get some changes to the CLI functionality that are breaking changes, or
potentially bugs.

### recursiveInstall

* Default: **true**
* Type: **Boolean**

If this is enabled, the primary behaviour of `pnpm install` becomes that of
`pnpm install -r`, meaning the install is performed on all workspace or
subdirectory packages.

Else, `pnpm install` will exclusively build the package in the current
directory.

### recursiveUpdate

* Default: **false**
* Type: **Boolean**

If this is enabled, an unfiltered `pnpm update` runs recursively across every
workspace project, like `pnpm update -r`. It only takes effect inside a real
workspace (`pnpm-workspace.yaml` present); outside a workspace it has no
effect. An explicit `--recursive` / `--no-recursive` flag overrides the
setting.

Can be set via CLI flag, environment variable, or `pnpm-workspace.yaml`:

```sh
pnpm update --recursive-update
PNPM_CONFIG_RECURSIVE_UPDATE=true pnpm update
```

```yaml title="pnpm-workspace.yaml"
recursiveUpdate: true
```

### engineStrict

* Default: **false**
* Type: **Boolean**

If this is enabled, installation fails when the project or a dependency
declares an `engines.node` range that does not accept the current Node.js
version. When it is disabled, the install continues. An incompatible project
prints a warning, and the incompatible required dependencies are listed at the
end of the install output.

Regardless of this setting, installation fails if the project's `engines.pnpm`
does not accept the running pnpm version.

Optional dependencies are exempt, because a package that pnpm may skip is not
required to be compatible. Since v12.0.0 the exemption follows the edge rather
than the subtree: an incompatible package reached through a regular
`dependencies` edge of a package that is being installed fails the install, even
when the subtree it sits in hangs off an `optionalDependencies` entry. pnpm 11
installs it and prints an install-check warning instead. A package reachable
only through optional edges, or through a package that was itself skipped, is
still skipped in both versions ([#13286](https://github.com/pnpm/pnpm/issues/13286)).

### npmPath

* Type: **path**

The location of the npm binary that pnpm uses for some actions, like publishing.

### pmOnFail

* Default: **download**
* Type: **download**, **error**, **warn**, **ignore**

Overrides the `onFail` behavior of both the `packageManager` field and `devEngines.packageManager` when the running pnpm version does not match the declared one.

* `download`: download and run the declared pnpm version (this is the default and matches the previous `managePackageManagerVersions: true` behavior).
* `error`: fail the command (equivalent to the previous `packageManagerStrictVersion: true`).
* `warn`: print a warning but continue (equivalent to the previous `packageManagerStrict: false` or `COREPACK_ENABLE_STRICT=0`).
* `ignore`: skip the check entirely (equivalent to the previous `managePackageManagerVersions: false`). Useful when version management is handled by an external tool such as asdf, mise, or Volta.

A part of the configuration pnpm cannot read does not stop it from switching to the declared pnpm version, which reads the configuration itself. pnpm leaves out only what it cannot read, so it switches only when the `pmOnFail` it can read is `download`.

Can be set via CLI flag, environment variable, the [global configuration file](../cli/config.md), or `pnpm-workspace.yaml`:

```sh
pnpm install --pm-on-fail=ignore
pnpm_config_pm_on_fail=ignore pnpm install
pnpm config set --global pm-on-fail ignore
```

```yaml title="pnpm-workspace.yaml"
pmOnFail: ignore
```

This setting replaces the removed `managePackageManagerVersions`, `packageManagerStrict`, and `packageManagerStrictVersion` settings, as well as the `COREPACK_ENABLE_STRICT` environment variable.

Migration:

| Removed setting                       | Replace with                   |
| ------------------------------------- | ------------------------------ |
| `managePackageManagerVersions: true`  | `pmOnFail: download` (default) |
| `managePackageManagerVersions: false` | `pmOnFail: ignore`             |
| `packageManagerStrict: false`         | `pmOnFail: warn`               |
| `packageManagerStrictVersion: true`   | `pmOnFail: error`              |
| `COREPACK_ENABLE_STRICT=0`            | `pmOnFail: warn`               |

See also [`pnpm with`](../cli/with.md) for running pnpm at a specific version without changing this setting.

## Node.js settings

### nodeVersion

* Default: the value returned by **node -v**, without the v prefix
* Type: **exact semver version (not a range)**

The Node.js version to use when checking a package's `engines` setting.

It does not change the Node.js version that names the global virtual store directories or keys the side-effects cache. Those follow the Node.js runtime that pnpm installs for the project, then the `node` on `PATH`.

If you want to prevent contributors of your project from adding new incompatible dependencies, use `nodeVersion` and `engineStrict` in a `pnpm-workspace.yaml` file at the root of the project:

```yaml title="pnpm-workspace.yaml"
nodeVersion: 12.22.0
engineStrict: true
```

This way, even if someone is using Node.js v22, they will not be able to install a new dependency that doesn't support Node.js v12.22.0.

### runtime

* Default: **true**
* Type: **Boolean**

When `false`, installing commands such as `pnpm install`, `pnpm add`, and `pnpm dedupe` skip the runtimes declared in [`devEngines.runtime`](../package_json.md#devenginesruntime) and `engines.runtime`. This works like [`--no-runtime`](../cli/install.md#--no-runtime). pnpm reads this setting from `pnpm-workspace.yaml`, `pnpm_config_runtime`, and `--config.runtime`, not from the global configuration file.

```yaml title="pnpm-workspace.yaml"
runtime: false
```

### runtimeOnFail

* Default: **undefined**
* Type: **download**, **error**, **warn**, **ignore**

Overrides the `onFail` field of [`devEngines.runtime`](../package_json.md#devenginesruntime) (and `engines.runtime`) in the root project's `package.json`. This is useful when you want a different local behavior than what is written in the manifest, for instance, forcing pnpm to download the declared runtime even when the manifest sets `onFail: "warn"`:

```yaml title="pnpm-workspace.yaml"
runtimeOnFail: download
```

Since v12.5.0, this setting also controls Python interpreter downloads when no installed interpreter satisfies a project. The unset default permits Python downloads. `warn` and `ignore` use an available interpreter even when it does not satisfy `requires-python`; `error` refuses the install.

Since v12.11.0, `error`, `warn`, and `ignore` also stop pnpm from installing the [Rust toolchain](../cargo.md#rust-toolchain) a toolchain file names.

### tools

Added in: v12.5.0

* Default: **undefined**
* Type: **Object**

Configure download sources for the programs pnpm installs. Set `tools` in the [global configuration file](../cli/config.md) with `pnpm config set --global --json tools`, or as JSON in `PNPM_CONFIG_TOOLS`. Tool mirrors in `pnpm-workspace.yaml` are ignored.

```yaml title="config.yaml"
tools:
  node:
    mirror: https://mirror.example.com/node/download
    channels:
      nightly: https://nightly.example.com/
  bun:
    mirror: https://mirror.example.com/bun
  python:
    mirror: https://mirror.example.com/python-build-standalone/releases
  rust:
    mirror: https://mirror.example.com/rust
  github:
    mirror: https://pnpr.example.com/files/~releases
```

`mirror` supplies the base URL for the tool's own download layout. Only `node`, `bun`, `python`, `rust`, and `github` are accepted. A Rust mirror serves the layout of `https://static.rust-lang.org`, as `RUSTUP_DIST_SERVER` does for rustup. Only Node.js supports `channels`: a channel entry overrides the mirror for that release channel, and other channels use `mirror`.

For Node.js, `mirror` has the release channel appended to it. For example, `mirror: https://mirror.example.com/node/download` uses `https://mirror.example.com/node/download/release/` for stable releases. A `channels` entry is the complete base URL for that channel. To use a mirror whose stable releases are under `/node/`, configure `channels.release`:

```yaml title="config.yaml"
tools:
  node:
    channels:
      release: https://npmmirror.com/mirrors/node/
      rc: https://npmmirror.com/mirrors/node-rc/
      nightly: https://npmmirror.com/mirrors/node-nightly/
```

`github.mirror` is where pnpm reads GitHub releases for [`gh-release:` and `aqua:` tools](../tools.md#tools-from-github-releases). It is a pnpr [GitHub release mirror](/pnpr/file-mirrors#github-releases). pnpm reads the API, release downloads from `https://github.com`, and the aqua registry through it. The mirror receives the credential configured for its URL. `pnpm-lock.yaml` still records each download's `https://github.com` URL, so a lockfile works with and without the mirror.

`pnpm pack-app` downloads its embedded Node.js through `tools.node`. The legacy `node-mirror:<channel>` setting continues to work as a channel mirror.

### nodeDownloadMirrors

* Default: **undefined**
* Type: **Record&lt;string, string&gt;**

:::note

Since v12.5.0, prefer [`tools.node`](#tools) for machine-level mirrors. `nodeDownloadMirrors` remains supported for compatibility. `pnpm pack-app` uses only `tools.node`.

:::

Configure custom Node.js download mirrors in `pnpm-workspace.yaml`. The keys are release channels (`release`, `rc`, `nightly`, `v8-canary`, etc.) and each value is the complete base URL for its channel. For example, the `release` URL below downloads checksums from `https://npmmirror.com/mirrors/node/v<version>/SHASUMS256.txt`.

The project-aware global `node` command does not automatically load workspace mirror settings. Configure its mirror in the global configuration file or the environment. See [Runtime download mirrors](../global-packages.md#runtime-download-mirrors) for workspace-directory environment overrides and failures with `pnpm: failed to prepare node@runtime:...`.

When multiple mirror settings are configured, `tools.node.channels.<channel>` takes precedence over `nodeDownloadMirrors.<channel>`, which takes precedence over `tools.node.mirror`.

Here is how pnpm may be configured to download Node.js from a mirror in China:

```yaml title="pnpm-workspace.yaml"
nodeDownloadMirrors:
  release: https://npmmirror.com/mirrors/node/
  rc: https://npmmirror.com/mirrors/node-rc/
  nightly: https://npmmirror.com/mirrors/node-nightly/
```

Since v12.4.0, a mirror is machine-level configuration as well: set it in the
[global configuration file](../cli/config.md) with
`pnpm config set --global node-download-mirrors`, or in the environment as
`PNPM_CONFIG_NODE_DOWNLOAD_MIRRORS`, so every project on the machine downloads
Node.js from it.

Since v12.2.0, downloads from a mirror carry the npm registry credentials
configured for that URL, including bearer tokens, basic auth, and `tokenHelper`,
so a mirror behind an authenticating proxy works without a separate credential.
