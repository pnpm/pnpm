---
id: shim
title: "pnpm shim <cmd>"
---

Added in: v12.0.0-rc.6

Manage project-aware command shims.

A shim created by this command has no global installation behind it. It exists only to let the project you are standing in decide what runs: `pnpm shim add yarn` links a `yarn` command that runs whatever version the current project pins, and provisions that version on demand. On a machine that has only pnpm, that is what makes `yarn` work inside a Yarn project.

Creating a shim is always deliberate. Nothing writes one as a side effect of [`pnpm setup`](./setup.md) or an install, because a shim shadows whatever the rest of your `PATH` resolved before it.

## Commands

### add

```sh
pnpm shim add <pkg>...
```

Links a shim for every bin of each package into the global bin directory (`pnpm bin -g`), and records the package in the [`globalShims`](../settings/other.md#globalshims) setting so the shims actually dispatch.

```sh
pnpm shim add yarn
```

The [package managers pnpm provisions](../package-managers.md) (`npm`, `yarn`, `bun`) need no lookup: their bins are known up front, aliases included (`yarn` and `yarnpkg`, `npm` and `npx`). Since v12.11.0, `pnpm shim add rust` adds shims for the tools of a [Rust toolchain](../cargo.md#rust-toolchain): `cargo`, `cargo-clippy`, `cargo-fmt`, `clippy-driver`, `rustc`, `rustdoc`, and `rustfmt`. For any other package, the bins are read from the package's published manifest; a package that publishes no bin fails with `ERR_PNPM_SHIM_NO_BINS`.

A bin that is already in the global bin directory belongs to something else (a globally installed package, or another package's shim), so the command refuses with `ERR_PNPM_SHIM_BIN_CONFLICT` rather than taking a working command away.

Adding a shim while `globalShims: false` is set fails with `ERR_PNPM_SHIMS_DISABLED`: that setting turns every project-aware shim off, so the shim would sit on `PATH` doing nothing.

Without a package, the command fails with `ERR_PNPM_SHIM_NO_PACKAGE`. If no global bin directory is configured, it fails with `ERR_PNPM_NO_GLOBAL_BIN_DIR`. Run [`pnpm setup`](./setup.md) to create one. `pnpm shim` without a subcommand fails with `ERR_PNPM_SHIM_NO_SUBCOMMAND`.

### rm

```sh
pnpm shim rm <pkg>...
```

Aliases: `remove`, `uninstall`

Removes the package's shims and the `globalShims` entry that `add` recorded for it.

### ls

```sh
pnpm shim ls
```

Alias: `list`

Lists every shim in the global bin directory with the policy governing it:

```text
yarn (auto): yarn, yarnpkg
```

### repair

Added in: v12.32.0

```sh
pnpm shim repair
```

Replaces every existing project-aware global shim with the pnpm executable
running this command. Targets and [`globalShims`](../settings/other.md#globalshims)
settings stay unchanged. Legacy shims are migrated, and unrelated commands in
the global bin directory are left alone. A recorded shim whose executable is
missing is restored.

A recorded shim keeps its command name until it is removed. If another
installer has replaced the executable but left the shim recorded,
`pnpm shim repair` republishes the shim. Remove a shim created by
`pnpm shim add` with `pnpm shim rm <pkg>`. For a globally installed package,
use `pnpm remove -g <pkg>` before reusing its name. If the package also has a
shim created by `pnpm shim add`, removing the package restores that shim, so
remove the shim as well.

Run this after upgrading pnpm through Homebrew or another external installer.
Existing shims can otherwise keep running the older pnpm even after its
installation directory is removed. [`pnpm doctor`](./doctor.md#global-shims)
lists the shims that need a repair. `pnpm self-update` refreshes the shims
automatically, but is unavailable for Homebrew installations.

The command takes no package arguments and adds no shims if none exist.

## How a version is chosen

A shim resolves the project you are standing in, walking up from the current working directory:

* For a **package manager**, the project's [`packageManager`](../package_json.md) or [`devEngines.packageManager`](../package_json.md#devenginespackagemanager) pin decides the version, and pnpm provisions it. The pin outranks a copy of that package manager installed globally, because it is the project's own statement of what installs it.
* For the **Rust tools**, the nearest `rust-toolchain.toml` (or `rust-toolchain`) decides the toolchain, read the way rustup reads it. pnpm installs that toolchain into the store on first use and runs the tool with the toolchain's `bin` directory first on `PATH`. It also sets `RUSTUP_TOOLCHAIN` to the toolchain, so a rustup proxy that Cargo runs, such as `cargo-clippy` in `~/.cargo/bin`, runs the same toolchain. A toolchain is a release the Rust project signed, so it runs without the confirmation prompt. Where no toolchain file applies, the toolchain [`pnpm add -g rust`](./add.md#adding-the-rust-toolchain) installed runs, and without one the next command of the same name on `PATH`, such as rustup's. Where the nearest toolchain file is one pnpm leaves to rustup, the next command on `PATH` runs. So does a command in a directory with a `rustup override set` override at or below the toolchain file. A Rust shim switched off, through `globalShims` or `PNPM_SHIM_BYPASS`, also runs the next command on `PATH`.
* For **any other package**, the project's `node_modules/.bin/<name>` is used.

A `+<toolchain>` argument or `RUSTUP_TOOLCHAIN` outranks the toolchain file, as it does for rustup:

* A release, such as `cargo +nightly-2026-01-01 build`, goes to rustup when the next command on `PATH` is a rustup proxy. Since v12.25.0, without rustup, pnpm installs the release into the store and runs it. The release gets the profile, components, and targets of the nearest toolchain file, unless that file is one pnpm leaves to rustup.
* Since v12.25.0, a `RUSTUP_TOOLCHAIN` that is the absolute path of a toolchain directory runs the command from that directory.
* Any other name, such as a toolchain linked with `rustup toolchain link`, goes to the next command on `PATH`.

If nothing in the project provides the command, the globally installed version runs. A shim never makes a command fail merely because dispatch did not apply.

The [trust rules](../global-packages.md#trust) of project-aware global bins apply here too: an npm-published package manager is verified against npm's signature for its exact version and switches without asking, while Bun and Yarn 6 arrive as checksum-pinned platform archives and go through the confirmation prompt. That answer is remembered per project *and* per binary, so moving the project's pin to another version asks again.

## The shim is a real executable

Since v12.3.0, every project-aware global command pnpm writes is a native
executable on every platform: the shims `pnpm shim add` creates, and the `node`,
`deno`, and `bun` commands. On Windows that means `<name>.exe` instead of the
`.cmd` and `.ps1` pair earlier pnpm 12 releases wrote.

The practical difference is that a shell no longer sits between you and the
command, so environment variables whose names are not valid shell identifiers
survive the hop. Shims written by an earlier pnpm 12 are replaced on the next
global install, `pnpm self-update`, or [`pnpm shim repair`](#repair).

## Related

* [Other package managers](../package-managers.md)
* [Project-aware global bins](../global-packages.md#project-aware-global-bins)
* [`globalShims`](../settings/other.md#globalshims)
