---
id: shim
title: "pnpm shim <cmd>"
---

Added in: v12.0.0-rc.6 (pnpm v12 only)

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

The [package managers pnpm provisions](../package-managers.md) (`npm`, `yarn`, `bun`) need no lookup: their bins are known up front, aliases included (`yarn` and `yarnpkg`, `npm` and `npx`). Since v12.11.0, `pnpm shim add rust` adds shims for the tools of a [Rust toolchain](../cargo.md#rust-toolchain): `cargo`, `cargo-clippy`, `cargo-fmt`, `clippy-driver`, `rustc`, `rustdoc`, and `rustfmt`. Since v12.25.0 it also adds a [`rustup` shim](#the-rustup-shim). For any other package, the bins are read from the package's published manifest; a package that publishes no bin fails with `ERR_PNPM_SHIM_NO_BINS`.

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

## How a version is chosen

A shim resolves the project you are standing in, walking up from the current working directory:

* For a **package manager**, the project's [`packageManager`](../package_json.md) or [`devEngines.packageManager`](../package_json.md#devenginespackagemanager) pin decides the version, and pnpm provisions it. The pin outranks a copy of that package manager installed globally, because it is the project's own statement of what installs it.
* For the **Rust tools**, the nearest `rust-toolchain.toml` (or `rust-toolchain`) decides the toolchain, read the way rustup reads it. pnpm installs that toolchain into the store on first use and runs the tool from it. What the tool is run with depends on [whether the machine has rustup](#the-rustup-shim). A toolchain is a release the Rust project signed, so it runs without the confirmation prompt. Where no toolchain file applies, the toolchain [`pnpm add -g rust`](./add.md#adding-the-rust-toolchain) installed runs, and without one the next command of the same name on `PATH`, such as rustup's. Where the nearest toolchain file is one pnpm leaves to rustup, the next command on `PATH` runs. So does a command in a directory with a `rustup override set` override at or below the toolchain file. A Rust shim switched off, through `globalShims` or `PNPM_SHIM_BYPASS`, also runs the next command on `PATH`.
* For **any other package**, the project's `node_modules/.bin/<name>` is used.

A `+<toolchain>` argument or `RUSTUP_TOOLCHAIN` outranks the toolchain file, as it does for rustup:

* A release, such as `cargo +nightly-2026-01-01 build`, goes to rustup when the next command on `PATH` is a rustup proxy. Since v12.25.0, without rustup, pnpm installs the release into the store and runs it. The release gets the profile, components, and targets of the nearest toolchain file, unless that file is one pnpm leaves to rustup.
* Since v12.25.0, a `RUSTUP_TOOLCHAIN` that is the absolute path of a toolchain directory runs the command from that directory.
* Any other name, such as a toolchain linked with `rustup toolchain link`, goes to the next command on `PATH`.

### The rustup shim

Added in: v12.25.0

`pnpm shim add rust` and `pnpm add -g rust` also add a `rustup` shim. Run either again to add it beside Rust shims an earlier version created.

pnpm counts a machine as having rustup when a `rustup` other than the shim is on `PATH` or in `bin` under `CARGO_HOME`, which is `~/.cargo` by default.

With rustup:

* The `rustup` shim runs it.
* A Rust tool runs with its toolchain's `bin` directory first on `PATH`. `RUSTUP_TOOLCHAIN` is the directory of the toolchain, so a rustup proxy that Cargo runs, such as `cargo-clippy` in `~/.cargo/bin`, runs the same toolchain.

Without rustup, the shims stand in for it once the `rustup` shim is there:

* A Rust tool runs with the shims first on `PATH`, then its toolchain's `bin` directory. `RUSTUP_TOOLCHAIN` is the name rustup gives the toolchain, such as `1.95.0-x86_64-unknown-linux-gnu`. `RUSTUP_HOME` is a directory in the store where `toolchains/<name>` links to the toolchain. A tool that looks up `$RUSTUP_HOME/toolchains/$RUSTUP_TOOLCHAIN`, such as `cargo-dylint`, finds it there.
* A name holds one toolchain, as it does for rustup. A component or target that one project asks of a release is also there for the next project that names the same release.
* The `rustup` shim answers these commands from the store. It fails for every other command.

| Command | What it does |
| --- | --- |
| `rustup which [--toolchain <name>] <tool>` | Prints the path of the tool. |
| `rustup show active-toolchain` | Prints the name of the toolchain that applies in the current directory, and why. |
| `rustup run <name> <tool> [args]` | Runs a tool of the named toolchain. |
| `rustup toolchain install <name>... [--profile <profile>] [--component <names>] [--target <names>]` | Installs the release into the store. |
| `rustup component add [--toolchain <name>] <component>...` | Adds components to the toolchain. |
| `rustup target add [--toolchain <name>] <target>...` | Adds the standard library of other targets to the toolchain. |

A leading `+<toolchain>` argument selects the toolchain, as in `rustup +nightly which rustc`. A toolchain is a release, optionally followed by this machine's host, such as `nightly-2026-01-01-x86_64-unknown-linux-gnu`. Without a `rust-toolchain.toml`, an override, or a toolchain from [`pnpm add -g rust`](./add.md#adding-the-rust-toolchain), no toolchain is active and the commands that need one fail.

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
global install or `pnpm self-update`.

## Related

* [Other package managers](../package-managers.md)
* [Project-aware global bins](../global-packages.md#project-aware-global-bins)
* [`globalShims`](../settings/other.md#globalshims)
