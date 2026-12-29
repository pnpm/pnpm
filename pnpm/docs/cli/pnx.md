---
id: pnx
title: pnx
---

Aliases: `pnpm dlx`, `pnpx`

Fetches a package from the registry without installing it as a dependency, hotloads it, and runs whatever default command binary it exposes.

For example, to use `create-vue` anywhere to bootstrap a Vue project without
needing to install it under another project, you can run:

```sh
pnx create-vue my-app
```

This will fetch `create-vue` from the registry and run it with the given arguments.

You may also specify which exact version of the package you'd like to use:

```sh
pnx create-vue@next my-app
```

The `catalog:` protocol is also supported, allowing you to use versions defined in your workspace catalogs:

```sh
pnx shx@catalog:
```

## Running a package manager or a runtime

Added in: v12.0.0-rc.6

Naming one of the [package managers pnpm provisions](../package-managers.md) (`pnpm`, `npm`, `yarn`, `bun`), or a runtime (`node`, `deno`, `bun`), provisions the real thing instead of installing the npm package that shares its name:

```sh
pnx yarn@4 install
pnx npm@11 ci
pnx bun@1.3.0 install
pnx node@22 --version
```

The npm packages with those names are either a different line of the tool or a wrapper that downloads it. For example, Yarn 4 is published as `@yarnpkg/cli-dist`, so `pnx yarn@4` runs Yarn 4 itself, and `pnx node@22` runs that Node.js release.

A specifier that locates a package rather than asking for a released version installs what it names, unchanged:

```sh
pnx yarn@npm:yarn@1.22.22
pnx yarn@yarnpkg/berry
```

`--package` naming a package manager picks which of its commands to run:

```sh
pnx --package npm@11 npx create-something
```

### Running a Rust release

Added in: v12.11.1

`--package=rust@<channel>` runs a tool of that [Rust toolchain](../cargo.md#rust-toolchain) release, such as `cargo` or `rustc`. pnpm installs the release into the store first. The channel is written the way `rust-toolchain.toml` writes it, and a bare `rust` means `stable`.

```sh
pnx --package=rust@nightly-2026-01-01 cargo build --target wasm32-unknown-unknown
```

The release gets the profile, components, and targets of the `rust-toolchain.toml` that governs the current directory, plus the target of each `--target` argument.

### Running an executable of a crate

Added in: v12.25.0

A `crate:` specifier runs an executable of a crate from the [Cargo index](../cargo.md#registries). pnpm builds it from the crate's sources. A [Package URL](./add.md#package-urls) such as `pkg:cargo/ripgrep@14.1.1` names a crate too.

```sh
pnx crate:ripgrep@14 --version
pnx --package=crate:ripgrep rg --files
pnx pkg:cargo/ripgrep@14.1.1 --version
```

* The crate and its dependencies are downloaded into the store, as [`crate:` dependencies](../cargo.md) are, and compiled offline with the `stable` Rust toolchain, which pnpm installs.
* The dependencies are the ones the crate's `Cargo.lock` pins, as with `cargo install --locked`. A crate published without a `Cargo.lock` gets the newest versions its manifest accepts.
* A complete version, such as `crate:ripgrep@14.1.1`, names that release alone, as it does for `cargo install`. Any other version is a requirement, and without one the newest stable release runs.
* Without `--package`, the executable named after the crate runs, or else the only one the crate has.
* The executables are kept in the dlx cache for [`dlxCacheMaxAge`](../settings/node-modules.md#dlxcachemaxage).
* [`pnpm add -g crate:<name>`](../global-packages.md#crates) installs them globally.

:::warning

A build runs the build scripts and procedural macros of the crate and of everything it depends on. Naming a crate allows that, as `cargo install` does. [`--allow-build`](#--allow-build) does not apply. With `ignoreScripts`, pnpm refuses to build a crate.

:::

With [`runtimeOnFail`](../settings/cli.md#runtimeonfail) set to `error`, `warn`, or `ignore`, pnpm installs no toolchain and runs the `cargo` on `PATH`. `pnx` does not take this setting from `pnpm-workspace.yaml`. Set it with `--config.runtime-on-fail` or `PNPM_CONFIG_RUNTIME_ON_FAIL`.

## Options

### --package &lt;name\>

The package to install before running the command.

Example:

```sh
pnx --package=@pnpm/meta-updater meta-updater --help
pnx --package=@pnpm/meta-updater@0 meta-updater --help
```

Multiple packages can be provided for installation:

```sh
pnx --package=yo --package=generator-webapp yo webapp --skip-install
```

### --allow-build

A list of package names that are allowed to run build scripts during installation. Repeat the option or, since v12.23.0, separate names with commas.

Example:

```sh
pnx --allow-build=esbuild my-bundler bundle
```

The actual packages executed by `pnx` are allowed to run build scripts by default. So if in the above example `my-bundler` has to be built before execution, it will be built.

Prefixing a name with `!` denies its build scripts, including for the executed package itself:

```sh
pnx --allow-build=!my-bundler my-bundler bundle
```

When a dependency's build scripts are skipped, `pnx` prompts you to approve them in an interactive terminal. This also applies when reusing a cached install that still has builds awaiting approval. Approved scripts run before the requested command.

Approval decisions are saved in the isolated `pnx` cache. They do not change the calling project's build settings.

Without an interactive terminal, unapproved build scripts remain skipped. Use `--allow-build` to allow the dependencies whose scripts the command needs.

### --shell-mode, -c

Runs the command inside of a shell. Uses `/bin/sh` on UNIX and `cmd.exe` on Windows.

The command is run as a shell script, so `--package` is required to name the package to install:

```sh
pnx --package cowsay --package lolcatjs -c 'echo "hi pnpm" | cowsay | lolcatjs'
```

To run a shell command without installing a package, use `pnpm exec --shell-mode`.

### --minimum-release-age &lt;minutes\>, --minimum-release-age-exclude &lt;package-spec\>

Added in: v12.23.0

Set [`minimumReleaseAge`](../settings/dependency-resolution.md#minimumreleaseage) and [`minimumReleaseAgeExclude`](../settings/dependency-resolution.md#minimumreleaseageexclude) for this run, as they do for [`pnpm install`](./install.md).

### --cpu, --os, --libc

Choose which platform-tagged optional dependencies the `pnx` install keeps, by CPU architecture, operating system, and C library (`glibc` or `musl`). Repeat an option or separate values with commas:

```sh
pnx --cpu arm64,x64 --os linux some-cli
```

### --silent, -s

Only the output of the executed command is printed.

## Security and trust policies

`pnx` (and its `pnpm dlx` / `pnpx` aliases) honors the project-level security and trust policy settings when resolving and fetching the requested package:

* [`minimumReleaseAge`](../settings/dependency-resolution.md#minimumreleaseage), [`minimumReleaseAgeExclude`](../settings/dependency-resolution.md#minimumreleaseageexclude), [`minimumReleaseAgeStrict`](../settings/dependency-resolution.md#minimumreleaseagestrict)
* [`trustPolicy`](../settings/dependency-resolution.md#trustpolicy), [`trustPolicyExclude`](../settings/dependency-resolution.md#trustpolicyexclude), [`trustPolicyIgnoreAfter`](../settings/dependency-resolution.md#trustpolicyignoreafter)

This means `pnx` will refuse to execute freshly published or insufficiently trusted packages the same way a regular `pnpm install` would.

`pnx` ignores other project-local execution, hook, and directory settings in the current directory (`pnpmfile`, `globalPnpmfile`, `configDependencies`, `scriptShell`, `cacheDir`, `storeDir`, `ignoreScripts`, `overrides`, `packageExtensions`, and `patchedDependencies`), while keeping user-level global configuration active.
