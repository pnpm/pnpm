---
id: installation
title: Installation
---

## Prerequisites

pnpm 12 is a native executable and does not require Node.js after it is installed. The `pnpm` npm package installs on Node.js 18 or newer. The `npx get-pnpm` installer requires Node.js 22.13 or newer.

pnpm 12 is the current release line. The `latest` tag on npm points at it, so the commands below install pnpm 12 without naming a version.

### Supported platforms

pnpm 12 ships a prebuilt binary for each of these targets:

| Operating system | Architectures |
| --- | --- |
| Linux (glibc) | x64, arm64, riscv64, ppc64le, s390x, loong64 |
| Linux (musl) | x64, arm64 |
| macOS | arm64, x64 |
| Windows | x64, arm64 |
| FreeBSD | x64 |
| NetBSD | x64 |
| Android | arm64, x64 |

FreeBSD, ppc64le, s390x, RISC-V, and Android were added in v12.4.0. The NetBSD binary is built and tested on NetBSD 10. If your target has no prebuilt binary, try [building from source](#building-from-source) or install [pnpm 11](https://www.npmjs.com/package/pnpm/v/11).

For StackBlitz WebContainers, see the experimental [WebAssembly distribution](./webcontainers.md).

## Using pnpm

If you already have pnpm v11.10.0 or newer, update directly to pnpm 12:

```sh
pnpm self-update
```

## Using a standalone script

You may install pnpm even if you don't have Node.js installed, using the following scripts.

### On Windows

:::warning

Sometimes, Windows Defender may block our executable if you install pnpm this way.

Due to this issue, we currently recommend installing pnpm using [npm](#using-npm) on Windows.

:::

Using PowerShell:

```powershell
Invoke-WebRequest https://get.pnpm.io/install.ps1 -UseBasicParsing | Invoke-Expression
```

On Windows, Microsoft Defender can slow down installation of packages. You can add pnpm to Microsoft Defender's list
of excluded folders in a PowerShell window with administrator rights by executing:

```powershell
Add-MpPreference -ExclusionPath $(pnpm store path)
```

### On POSIX systems

```sh
curl -fsSL https://get.pnpm.io/install.sh | sh -
```

If you don't have curl installed, you would like to use wget:

```sh
wget -qO- https://get.pnpm.io/install.sh | sh -
```

:::tip

You may use the [pnpm runtime] command then to install Node.js.

:::

On Linux (kernel 5.9 or newer) with a LUKS2-encrypted NVMe SSD, `dm-crypt` queues reads and writes through kernel workqueues by default, which can slow down package installation. Find your `crypt` volume name with `lsblk -o NAME,TYPE,MOUNTPOINTS`, then bypass the workqueues and persist the setting in the LUKS2 header:

```sh
sudo cryptsetup refresh --perf-no_read_workqueue --perf-no_write_workqueue --persistent <crypt-volume-name>
```

### In a Docker container

```sh
# bash
wget -qO- https://get.pnpm.io/install.sh | env ENV="$HOME/.bashrc" SHELL="$(which bash)" bash -
# sh
wget -qO- https://get.pnpm.io/install.sh | env ENV="$HOME/.shrc" SHELL="$(which sh)" sh -
# dash
wget -qO- https://get.pnpm.io/install.sh | env ENV="$HOME/.dashrc" SHELL="$(which dash)" dash -
```

### Installing a specific version

Before running the install script, you may optionally set an env variable `PNPM_VERSION` to install a specific version of pnpm:

```sh
curl -fsSL https://get.pnpm.io/install.sh | env PNPM_VERSION=<version> sh -
```

### Installing without changing PATH

By default, the install scripts add pnpm to `PATH` through your shell configuration file, or on Windows, your user environment variables. To leave those unchanged, set `PNPM_NO_MODIFY_PATH=1`. pnpm is still installed in `PNPM_HOME`, and the installer prints the `PNPM_HOME` and `PATH` lines for you to add. This needs pnpm 12.16.0 or newer.

```sh
curl -fsSL https://get.pnpm.io/install.sh | env PNPM_NO_MODIFY_PATH=1 sh -
```

```powershell
$env:PNPM_NO_MODIFY_PATH='1'; Invoke-WebRequest https://get.pnpm.io/install.ps1 -UseBasicParsing | Invoke-Expression
```

## Using npm

```sh
npx get-pnpm
```

Node.js 22.13 or newer is needed to run this installer, but not to run pnpm afterwards.

To install without changing `PATH`, run `npx get-pnpm --no-modify-path`. See [Installing without changing PATH](#installing-without-changing-path).

You can also install the `pnpm` package globally with npm, which needs Node.js 18 or newer:

```sh
npm install -g pnpm@latest
```

:::tip

Do you wanna use pnpm on CI servers? See: [Continuous Integration](./continuous-integration.md).

:::

## Building from source

You can build pnpm 12.16.0 and later without installing pnpm, npm, or Node.js.

Install [rustup](https://rustup.rs/) and your platform's C and C++ build tools. Download and unpack the source code from the [pnpm releases page](https://github.com/pnpm/pnpm/releases). Run these commands from the root of the source tree.

```sh
cargo build --release --locked -p pnpm-cli --bin pnpm
./target/release/pnpm with current --version
```

The first command uses the Rust toolchain in `rust-toolchain.toml` and the dependencies pinned in `Cargo.lock`. The second prints the version you built. [`with current`](./cli/with.md) prevents pnpm from switching to the version pinned in `package.json`.

Copy `target/release/pnpm` (`target/release/pnpm.exe` on Windows) to a directory on your `PATH`.

## Inspecting the CLI's dependencies

To inspect the Rust dependencies of an official native pnpm executable without running it, extract it from the [release archive](https://github.com/pnpm/pnpm/releases). Run [`rust-audit-info`](https://crates.io/crates/rust-audit-info) on the extracted file.

```sh
rust-audit-info ./pnpm
```

On Windows, use `pnpm.exe`. The JSON lists packages and versions for the target platform. It includes build dependencies and can include optional dependencies whose code is absent from the executable. Older releases may have no embedded list.

## Compatibility

Here is a list of the supported pnpm versions with respective Node.js version support.

| Node.js    | pnpm 10 | pnpm 11 | pnpm 12 |
|------------|---------|---------|---------|
| Node.js 18 | ✔️       | ❌      | ✔️       |
| Node.js 20 | ✔️       | ❌      | ✔️       |
| Node.js 22 | ✔️       | ✔️       | ✔️       |
| Node.js 24 | ✔️       | ✔️       | ✔️       |
| Node.js 26 | ✔️       | ✔️       | ✔️       |

pnpm 12 only needs Node.js when it is installed from npm; the version installed by the standalone script runs without Node.js.

## Troubleshooting

If pnpm is broken and you cannot fix it by reinstalling, you might need to remove it manually from the PATH.

For example, a leftover install of an older, JavaScript-based pnpm earlier on PATH can shadow pnpm 12 and fail like this when running `pnpm install`:

```text
C:\src>pnpm install
internal/modules/cjs/loader.js:883
  throw err;
  ^



Error: Cannot find module 'C:\Users\Bence\AppData\Roaming\npm\pnpm-global\4\node_modules\pnpm\bin\pnpm.js'
←[90m    at Function.Module._resolveFilename (internal/modules/cjs/loader.js:880:15)←[39m
←[90m    at Function.Module._load (internal/modules/cjs/loader.js:725:27)←[39m
←[90m    at Function.executeUserEntryPoint [as runMain] (internal/modules/run_main.js:72:12)←[39m
←[90m    at internal/main/run_main_module.js:17:47←[39m {
  code: ←[32m'MODULE_NOT_FOUND'←[39m,
  requireStack: []
}
```

First, try to find the location of pnpm by running: `which pnpm`. If you're on Windows, run `where.exe pnpm.*`.
You'll get the location of the pnpm command, for instance:

```text
$ which pnpm
/c/Program Files/nodejs/pnpm
```

Now that you know where the pnpm CLI is, open that directory and remove any pnpm-related files (`pnpm.cmd`, `pnpx.cmd`, `pnpm`, etc).
Once done, install pnpm again and it should work as expected.

### pnpm fails to start with a Docker cache mount

The `install.sh` script places the pnpm executable in the store. With `PNPM_HOME=/pnpm`, mounting a BuildKit cache at `/pnpm/store` hides the executable for the duration of the `RUN` instruction, and pnpm exits with a `not found` error.

Mount the cache at a separate path and pass it to `pnpm install` with `--store-dir`, as in the [Docker examples](./docker.md#minimizing-docker-image-size-and-build-time).

```dockerfile
RUN --mount=type=cache,target=/var/cache/pnpm \
    pnpm install --store-dir /var/cache/pnpm
```

## Updating pnpm

To update pnpm, run the [`self-update`] command:

```sh
pnpm self-update
```

[`self-update`]: ./cli/self-update.md

## Uninstalling pnpm

If you need to remove the pnpm CLI from your system and any files it has written to your disk, see [Uninstalling pnpm].

[Uninstalling pnpm]: ./uninstall.md
[pnpm runtime]: ./cli/runtime.md
