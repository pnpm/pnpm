---
id: global-packages
title: Global Packages
---

Global packages are CLI tools and utilities installed system-wide with `pnpm add -g`.

## Installing global packages

```sh
pnpm add -g <pkg>
```

For example:

```sh
pnpm add -g typescript prettier eslint
```

:::caution

Do not run these commands through `sudo`. pnpm keeps global packages and configuration in the invoking user's home directory. Commands that modify the global installation fail under `sudo` with `ERR_PNPM_SUDO_NOT_SUPPORTED`; read-only commands such as `pnpm bin -g` are unaffected.

:::

## Isolated installations

Each globally installed package (or group of packages installed together) gets its own isolated installation directory with its own `package.json`, `node_modules/`, and lockfile. This prevents global packages from interfering with each other through peer dependency conflicts, hoisting changes, or version resolution shifts.

Isolated installations are stored at `{pnpmHomeDir}/global/v11/{hash}/`, where the hash is derived from the set of packages installed together.

For example, running the following two commands:

```sh
pnpm add -g typescript
pnpm add -g prettier
```

creates two separate isolated installations. `typescript` and `prettier` each get their own `node_modules` tree and cannot affect each other's dependency resolution.

Installing multiple **space-separated** packages in a single command also creates a separate isolated install for each one:

```sh
pnpm add -g eslint prettier
```

`eslint` and `prettier` each get their own `node_modules` tree and lockfile and can be removed independently. `pnpm remove -g eslint` leaves `prettier` untouched.

To bundle multiple packages into the *same* isolated install (so they share a `node_modules` tree and lockfile, resolve peer dependencies against each other, and are removed together), pass them as a **comma-separated** list:

```sh
pnpm add -g eslint,prettier
```

Here `eslint` and `prettier` form a single install group. Removing either with `pnpm remove -g` removes the whole group.

`pnpm add -g <pkg>` replaces every existing group that contains `<pkg>`. After `pnpm add -g eslint`, the `eslint,prettier` group is gone, and so are `prettier` and its bins. To keep the group, add it again as a whole (`pnpm add -g eslint,prettier`), or use `pnpm update -g`.

The two forms can be mixed. For example:

```sh
pnpm add -g eslint,prettier typescript
```

bundles `eslint` and `prettier` into one isolated install while installing `typescript` on its own.

## Directory layout

The contents of `{pnpmHomeDir}/global/v11/` look like:

```text
{pnpmHomeDir}/global/v11/
├── {hash-A}              → symlink → ./{hash-A-target}/
├── {hash-A-target}/      ← isolated install dir
│   ├── package.json      ← lists the packages installed together
│   ├── pnpm-lock.yaml    ← lockfile for this install group
│   └── node_modules/
│       ├── <pkg>/        ← top-level dep, symlinked into the global virtual store
│       └── .pnpm/        ← the group's install state
├── {hash-B}              → symlink → ./{hash-B-target}/
└── {hash-B-target}/      ← another isolated install dir
```

- The `{hash}` entries are symlinks; pnpm scans for them to enumerate active installs.
- The targets are real directories that act as ordinary pnpm projects. Each has its own `package.json` and lockfile.
- By default, the package contents live in the [global virtual store](./global-virtual-store.md) at `{storeDir}/links`, outside this directory. Each install group's direct dependencies (the entries at the root of its `node_modules/`) are symlinks into that store, so install groups that depend on the same package share one copy. With `virtualStoreType: project`, each install group keeps its packages in its own `node_modules/.pnpm`.
- Bin shims live in `{pnpmHomeDir}/bin/` and point through the appropriate install group's `node_modules`.

When a package is removed or its install group is replaced, the hash symlink is updated. Orphaned target directories older than five minutes are removed at the start of the next `pnpm add -g`, `pnpm update -g`, or `pnpm self-update`.

## Listing global packages

```sh
pnpm list -g
pnpm list -g --json        # machine-readable
pnpm list -g --parseable   # paths only
```

Because each install group has its own lockfile, listing across multiple groups can only reliably aggregate the top-level packages they were installed with. Transitive dependency trees from different groups can't be coherently merged. As a result:

- `pnpm list -g` (default `--depth=0`) always works and shows every globally installed package.
- `pnpm list -g --depth=<n>` (with `n > 0`) shows the full dependency tree only when:
  - there is just one global install group, or
  - a positional argument narrows the request to a single install group, e.g. `pnpm list -g eslint --depth=1`.

If `--depth>0` is requested but the request can't be narrowed to a single install group, pnpm errors with `ERR_PNPM_GLOBAL_LS_DEPTH_NOT_SUPPORTED`.

## Managing global packages

| Command | Description |
|---|---|
| `pnpm add -g <pkg>` | Install a package globally |
| `pnpm remove -g <pkg>` | Remove a globally installed package (if it was bundled into an install group, the whole group is removed) |
| `pnpm update -g [pkg]` | Update global packages (re-installs a package into a new isolated directory when its resolved dependency graph changed) |
| `pnpm list -g` | List all globally installed packages |
| `pnpm outdated -g` | Check global packages for newer versions |
| `pnpm approve-builds -g` | Approve the build scripts of global packages |

:::note

`pnpm install -g` (without arguments) is not supported. Use `pnpm add -g <pkg>` to install specific packages.

:::

These cannot be installed globally:

* pnpm itself. `pnpm add -g pnpm` fails with `ERR_PNPM_GLOBAL_PNPM_INSTALL`. Use [`pnpm self-update`](./cli/self-update.md).
* A package with a bin that a [`pnpm shim`](./cli/shim.md) already provides. It fails with `ERR_PNPM_GLOBAL_BIN_CONFLICT`.
* Python dependencies.

`pnpm add -g rust` installs a [Rust toolchain](./cargo.md#rust-toolchain), not the npm package named `rust`.

## Tools from their publishers

Added in: v12.28.0

`pnpm add -g` installs [`aqua:` and `gh-release:` tools](./tools.md#tools-from-their-publishers) and links their commands into the global bin directory.

```sh
pnpm add -g just@aqua:casey/just
pnpm add -g cargo-insta@gh-release:mitsuhiko/insta
pnpm update -g just
pnpm remove -g just
```

* The group's `package.json` lists the tool under `devDependencies`, the only group a tool can be in.
* Each command is an executable in the global bin directory, `<command>.exe` on Windows. Cargo can run it as a subcommand.
* `pnpm update -g` stays inside the range the tool was added with. `--latest` moves it to the newest stable release.
* `pnpm list -g` and `pnpm outdated -g` include the tool.
* A tool whose release has no download for the host fails with `ERR_PNPM_PACKAGE_MANAGER_NO_MATCHING_PLATFORM_VARIANT`, which lists the platforms it has downloads for.

## Crates

Added in: v12.25.0

`pnpm add -g crate:<name>` builds the executables of a crate, as [`pnx crate:<name>`](./cli/pnx.md#running-an-executable-of-a-crate) does, and links them into the global bin directory.

```sh
pnpm add -g crate:ripgrep@14
pnpm update -g crate:ripgrep
pnpm remove -g crate:ripgrep
```

* `pnpm list -g` lists the crate as `crate:<name>`.
* Each command is an executable in the global bin directory, `<name>.exe` on Windows. Cargo can run it as a subcommand and rustc as a linker.
* `pnpm update -g` stays inside the version requirement the crate was added with. `--latest` moves it to the newest stable release. If the crate was added with a requirement, that release becomes the new one. If [`minimumReleaseAge`](./settings/dependency-resolution.md#minimumreleaseage) holds back every release newer than the installed one, the crate keeps its installed release.
* A crate fails with `ERR_PNPM_GLOBAL_BIN_CONFLICT` when the global bin directory already has a command named like one of its executables, unless the command is the crate's own from an earlier install. So does a package that brings a bin a crate holds.
* `pnpm outdated -g` does not check crates.

:::warning

A build runs the build scripts and procedural macros of the crate and of everything it depends on, as `cargo install` does. Adding a crate allows that for the releases `pnpm update -g` later moves it to. With `ignoreScripts`, pnpm refuses to build a crate.

:::

### Running a crate with rustup

Added in: v12.25.0

Some Cargo tools ask rustup for the toolchains they use. [dylint](https://github.com/trailofbits/dylint) is one: it builds its lints with a nightly toolchain that it gets from rustup. Add `rustup` to the crate, separated by a comma, to give the crate a rustup of its own:

```sh
pnpm add -g crate:cargo-dylint,rustup crate:dylint-link
```

* pnpm downloads rustup from the Rust distribution server, or from [`tools.rust.mirror`](./settings/cli.md#tools). `rustup@1.29.3` names a version, and without one the newest stable release is installed. `pnpm update -g` keeps the version the crate was added with.
* The commands of the crate run with that rustup's `cargo`, `rustc`, and other proxies first on `PATH`. `RUSTUP_TOOLCHAIN`, `CARGO`, `RUSTC`, and `RUSTDOC` are not passed on, so rustup chooses the toolchain, as it does from a `rust-toolchain.toml`.
* In a directory that no `rust-toolchain.toml` covers, rustup uses the default toolchain of that home. pnpm sets `stable` as the default when the home has no `settings.toml`, and leaves a home that has one unchanged. rustup downloads the toolchain the first time it is used.
* That rustup keeps its toolchains in the pnpm store, under `rustup/home`. It does not read or change `~/.rustup`, and a rustup on `PATH` is not needed. Every crate added with `rustup` shares that home.
* Every crate in the comma-separated group runs with rustup. Each one is still installed, updated, and removed on its own.
* Adding the crate again without `rustup` makes it run as any other crate does. Removing the crate leaves rustup and its toolchains in the store.
* Outside a group that holds a crate, `pnpm add rustup` installs rustup from the Rust distribution server. Use `rustup@npm:rustup` to install the npm package. In a project's `devDependencies`, `"rustup": "tool:*"` (or `pnpm add -D rustup`) installs the `rustup` command. It does not give a crate tool the proxies of the group form.

:::warning

The Rust project publishes rustup with a SHA-256 checksum and no signature. pnpm checks the download against that checksum, which comes from the same server.

:::

## Binaries location

Globally installed binaries are stored in a `bin` subdirectory of `PNPM_HOME` (i.e., `$PNPM_HOME/bin/`). This keeps the `PNPM_HOME` directory clean. Internal directories like `global/` and `store/` don't pollute shell autocompletion when `PNPM_HOME` is on PATH.

Run [`pnpm setup`](./cli/setup.md) to update your shell configuration so that `$PNPM_HOME/bin` is on your PATH.

You can check the current global bin directory with:

```sh
pnpm bin -g
```

## Project-aware global bins

Added in: v12.0.0-rc.2

Global commands can follow the project you are standing in. When you run a global command from inside a project that asks for a different version of the same tool, pnpm runs the version the project asks for.

The most useful case is Node.js itself. Given a project that pins its runtime:

```json title="package.json"
{
  "devEngines": {
    "runtime": {
      "name": "node",
      "version": "^22.0.0",
      "onFail": "download"
    }
  }
}
```

a bare `node` inside that directory runs Node.js 22, even if your global Node.js is a different major:

```sh
cd ~/projects/legacy-app
node --version   # v22.x.x — the version the project pins
cd ~
node --version   # your globally installed version
```

No shell hooks, `.bashrc` edits, or `use`-style commands are involved. The shims pnpm writes into the global bin directory do the dispatch themselves.

### How a version is chosen

pnpm walks up from the current working directory to the nearest project that provides the command, then:

* For the **runtimes** (`node`, `deno`, `bun`), only a runtime pin counts: [`devEngines.runtime`](./package_json.md#devenginesruntime), then `engines.runtime`. For `node`, since v12.7.0, a `.node-version` or `.nvmrc` file also counts (see [below](#nvmrc-and-node-version)). The pinned version is downloaded into the [global virtual store](./global-virtual-store.md) on demand and executed directly. The project's `node_modules/.bin` is never consulted for a runtime, so a dependency cannot supply the `node` you run.
* For the **[package managers](./package-managers.md)** (`npm`, `yarn`, `bun`), added in v12.0.0-rc.6, the project's `packageManager` or [`devEngines.packageManager`](./package_json.md#devenginespackagemanager) pin counts, and pnpm provisions that version on demand. The pin outranks a copy of that package manager installed globally, because it is the project's own statement of what installs it.
* For **any other package**, the project's `node_modules/.bin/<name>` is used.

Directories inside the pnpm home are skipped, since global installs are not projects.

If the project provides nothing, or the lookup is declined, the globally installed version runs. Commands never fail merely because dispatch did not apply.

### pnpm itself

Added in: v13.0.0

`pnpm`, `pn`, `pnpx`, and `pnx` in the global bin directory are shims too, written by [`pnpm setup`](./cli/setup.md) and [`pnpm self-update`](./cli/self-update.md). A `pnpm self-update` to a version older than v13 replaces them with that version's own bins. A command whose shim belongs to another globally installed package keeps running that package.

On Windows, they are `.exe` files, so no batch file stands between the shell and pnpm. A quoted `^` in a [filter](./filtering.md) such as `--filter "@scope/app^..."` reaches pnpm as typed. The shell's own quoting rules still apply: `cmd.exe` reads an unquoted `^` as its escape character before pnpm starts. A `pnpm.cmd` stays beside `pnpm.exe` for programs that start it by name.

Inside a project that pins another pnpm version in `packageManager` or [`devEngines.packageManager`](./package_json.md#devenginespackagemanager), pnpm downloads that version and runs the command with it. Unlike the other shims, the project decides whether pnpm switches. [`pmOnFail`](./settings/cli.md#pmonfail) and the pin's `onFail` control it. `globalShims` and `PNPM_SHIM_BYPASS` have no effect on pnpm.

### Runtime download mirrors

Project-aware global runtime commands download their pinned versions using the [global configuration file](./cli/config.md) and environment settings. They do not automatically load the project's `pnpm-workspace.yaml`. A project's mirror settings still apply to runtime dependencies installed by `pnpm install`.

An explicit `PNPM_CONFIG_WORKSPACE_DIR` or `NPM_CONFIG_WORKSPACE_DIR` environment setting selects a workspace whose `pnpm-workspace.yaml` can supply settings, including `nodeDownloadMirrors`. Lowercase spellings of these variables also work.

For example, to use a Node.js mirror for the global `node` command, put this in the global configuration file:

```yaml title="config.yaml"
nodeDownloadMirrors:
  release: https://npmmirror.com/mirrors/node/
```

Alternatively, configure [`tools.node.channels.release`](./settings/cli.md#tools).

If `pnpm install` prints `pnpm: failed to prepare node@runtime:...`, check whether `node --version` fails the same way inside the project. A command launched through `node` can fail while preparing Node.js before the install starts. Check the mirror settings in the global configuration and any explicitly selected workspace, plus the `PNPM_CONFIG_TOOLS` and `PNPM_CONFIG_NODE_DOWNLOAD_MIRRORS` environment variables. See [mirror-setting precedence](./settings/cli.md#nodedownloadmirrors).

Runtime preparation failures explain which configuration applies, including workspace-directory environment overrides. For Node.js, the diagnostic also lists the global mirror settings and environment variables to check.

### `.nvmrc` and `.node-version`

Added in: v12.7.0

The `node` shim also reads the Node.js version from a `.node-version` or `.nvmrc`
file, so projects set up for nvm, fnm, or n work without a `devEngines.runtime`
entry:

```text title=".nvmrc"
22
```

The nearest directory that declares a Node.js runtime in any of these ways
decides the version. Within one directory, `package.json` takes precedence
over `.node-version`, which takes precedence over `.nvmrc`.

Both files accept a version or range, optionally prefixed with `v`, as well as
`node`, `stable`, `lts/*`, and LTS codenames such as `lts/jod`. Comments are
ignored. A value that only nvm can act on, such as `system`, `default`, or a
custom alias, is ignored, and the directory counts as unpinned.

### Trust

A project you `cd` into is not automatically allowed to run its own binaries in place of your global ones.

This section describes the default `auto` policy. Under `auto`:

* A **stable Node.js release** is verified against the Node.js release team's signatures before it runs, so it switches without asking. (On musl-based systems the matching builds are unsigned, so they fall under the prompt instead.)
* **Everything else** (Deno, Bun, Node.js prereleases, and any ordinary package you enable) asks once, per project and per candidate:

  ```text
  The project at "/home/user/projects/app" provides its own "tsc", which will be used
  instead of the globally installed one.
  Do you trust this project? [y/N]
  ```

* A **package manager pin** that resolves from the npm registry, such as `yarn@1` or `npm`, is verified against npm's signature, so it runs without asking. Bun and Yarn 6 release archives ask once, like everything else.

Answers are remembered in a machine-local registry, keyed to the project directory *and* to a fingerprint of the exact binary. If the binary or the providing package changes, pnpm asks again rather than reusing the old approval.

In CI and any non-interactive session, the question cannot be asked, so the global version runs and nothing is recorded.

The other two [policies](./settings/other.md#globalshims) change which candidates reach that question. `prompt` sends every candidate through it, including a signature-verified stable Node.js release; answers are still remembered, so it asks once per project and candidate rather than on every run. `always` skips the question entirely and switches straight away, which is also what makes it usable in CI, where a prompt would otherwise fall back to the global version.

There is one more guard that applies regardless of policy: the project's command must come from the **same package** as the global one. A project that ships a lookalike `tsc` from some other package does not match, and your global `tsc` runs.

### Which packages participate

Runtimes, Rust toolchain shims, and globally installed package managers participate by default. The Rust toolchain shims (`cargo`, `rustc`, and the other Rust tools) that `pnpm add -g rust` or `pnpm shim add rust` creates follow the project's [toolchain file](./cargo.md#rust-toolchain). Since v12.0.0-rc.6, installing a package manager globally (`pnpm add -g yarn`) also adds an entry for it, so it follows a project's pin the way a globally installed Node.js already follows `devEngines.runtime`. An entry you set yourself, including `false`, is left as you set it.

Enable others with [`globalShims`](./settings/other.md#globalshims), keyed by the providing package's name:

```yaml title="~/.config/pnpm/config.yaml"
globalShims:
  typescript: true
```

Because pnpm decides at install time which bins to give dispatching shims, a package that is already installed globally needs to be reinstalled after you enable it:

```sh
pnpm add -g typescript
```

Turning a package *off* needs no reinstall. The setting is re-read on every dispatch. The same setting disables dispatch per package, or entirely with `globalShims: false`. For a single command, set `PNPM_SHIM_BYPASS=1`:

```sh
PNPM_SHIM_BYPASS=1 node --version
```

A package that is not installed globally at all can still get a dispatching command, with [`pnpm shim add`](./cli/shim.md). That is what makes `yarn` work inside a Yarn project on a machine that has only pnpm.

:::note

`globalShims` is deliberately not read from a `pnpm-workspace.yaml`. It is read only from the global configuration file and the environment. See the [setting's documentation](./settings/other.md#globalshims) for details.

:::

## Global virtual store

Global installs use the [global virtual store](./global-virtual-store.md). Packages are stored at `{storeDir}/links` and shared across global installations. This avoids redundant fetches when multiple global packages depend on the same libraries.

## Registering local packages globally

To make a local package's binaries available system-wide, use `pnpm add -g .` from the package directory:

```sh
cd ~/projects/my-tool
pnpm add -g .
```

This registers the package's `bin` entries so they can be invoked from anywhere. See [`pnpm link`](./cli/link.md#add-a-binary-globally) for more details.

## Configuration

Global packages use the [global configuration](./configuring.md#global-configuration). To change a setting only for global packages, set it under [`globalPackagesConfig`](./configuring.md#settings-for-global-packages) in the global `config.yaml`.

Commands that act on global packages, such as `pnpm add -g` and `pnpm update -g`, read no `pnpm-workspace.yaml`. They ignore the caller project's file, even when `PNPM_CONFIG_WORKSPACE_DIR` points at that project. They also ignore a `pnpm-workspace.yaml` in the pnpm home directory and print a warning if one exists.

## Global package approval

Global packages with build scripts or agent skills require approval. In an interactive terminal outside CI, `pnpm add -g` and `pnpm update -g` prompt once for each install group that has build scripts or agent skills awaiting approval. Approved build scripts run before activation, and approved skills are linked after activation. Use [`pnpm approve -g`](./cli/permissions.md) to review pending approvals later.

You can also pre-approve builds using the `--allow-build` flag:

```sh
pnpm add -g --allow-build=esbuild esbuild
```

[`pnpm approve-builds --global`](./cli/approve-builds.md#--global--g)
lets you decide after the fact instead. It collects the packages awaiting approval from every
install group, asks about them once, and writes the decisions to
`globalPackagesConfig.permissions` in the global `config.yaml`, then rebuilds only the
groups that contain something you approved:

```sh
pnpm approve-builds -g
```
