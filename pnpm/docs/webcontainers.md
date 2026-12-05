---
id: webcontainers
title: StackBlitz WebContainers
---

The experimental `@pnpm/wasm` package runs pnpm inside a StackBlitz
WebContainer. It requires Node.js 22.13 or newer and shared WebAssembly memory.
The regular `pnpm` package runs a native executable, which WebContainers cannot
execute.

## Install pnpm

Install `@pnpm/wasm` with npm. It provides the `pnpm`, `pn`, `pnpx`, and `pnx`
commands:

```sh
npm install --global @pnpm/wasm
pnpm --version
pnpm install
```

Global installation needs a writable npm prefix. You can also add `@pnpm/wasm`
to a project and run it with `npx pnpm`.

Corepack and the `packageManager` field install the regular `pnpm` package,
so they cannot select this distribution. Projects that pin a different
package-manager version receive `ERR_PNPM_UNSUPPORTED_RUNTIME` when switching
would require installing a native distribution.
To keep using the installed WebAssembly distribution for such a project, set
[`pmOnFail`](./settings/cli.md#pmonfail) to `ignore`:

```yaml title="pnpm-workspace.yaml"
pmOnFail: ignore
```

To disable automatic version switching for one command instead, set
`npm_config_manage_package_manager_versions=false`:

```sh
npm_config_manage_package_manager_versions=false pnpm install
```

## Build the distribution

Check out the pnpm repository and follow the toolchain setup in
[the WASM runtime guide](https://github.com/pnpm/pnpm/tree/main/pnpm/wasm).
From the repository root, run:

```sh
pnpm build:pnpm:wasm
pnpm pack:pnpm:wasm
```

The result is `target/pnpm-wasm.tgz`, the `@pnpm/wasm` package. The `pnpm
WebAssembly` CI workflow also uploads this tarball after its browser tests pass.
Copy it into the WebContainer and install it with
`npm install --global ./pnpm-wasm.tgz`.

## Runtime differences

Filesystem access, HTTP requests, and child processes use the WebContainer's
Node.js APIs. Lifecycle scripts run inside the same container and keep pnpm's
build-approval rules. Packages that require native executables or native Node.js
addons remain subject to WebContainer limitations.

The built-in commands use the same CLI as other pnpm distributions, with these
host-specific limits:

- `pnpm bugs`, `pnpm docs`, `pnpm login`, and `pnpm repo` cannot open a
  browser. They print the URL when a browser action is needed.
- `pnpm setup` and `pnpm self-update` cannot install or switch the WebContainer
  distribution. `pnpm pack-app` cannot run its native app builder.
- `pnpm patch` and `pnpm patch-remove` work. `pnpm patch-commit` supports
  text-file changes and mode-only changes within these limits:
  - Each package snapshot can contain at most 100,000 filesystem entries.
  - Both snapshots together can contain at most 64 MiB of file contents.
  - Each changed text file can contain at most 100,000 lines.
  - A generated diff can contain at most 128 MiB.
  - Changes to binary file contents, symbolic links, and file names that are
    not UTF-8 or contain control characters or backslashes return an error.

When pnpm grants inherited permissions to a directory, it changes the mode
through an open handle and verifies the result. If the host cannot apply the
change, pnpm fails with an "Operation not supported" error. If the directory
moves during a successful change, pnpm attempts to restore the original mode
on that directory and fails the command. If restoration fails, the directory
may retain the added permissions. The directory walk still resolves each path
component separately, so an untrusted process must not modify the store tree
while pnpm is working.

WebContainer's bundled npm applies its own package compatibility replacements.
This runtime does not use those private integrations. Select
WebAssembly alternatives explicitly when a dependency normally downloads native
code. For example, a Vite project can use these entries:

```yaml title="pnpm-workspace.yaml"
overrides:
  esbuild: npm:esbuild-wasm@^0.27.0
  rollup: npm:@rollup/wasm-node@^4.43.1
```

Choose replacement versions compatible with your project's dependency versions,
then run `pnpm install` and commit the updated lockfile. These overrides apply
wherever that workspace configuration is used, including outside WebContainers.

When pnpm redirects a subprocess's stdout or stderr to a file, it waits for the
redirected output to finish writing. A background descendant that inherits that
stream can keep pnpm waiting after the original subprocess exits. Close or replace
inherited redirected streams in background children.

The browser manages HTTP connections. Custom certificate authorities, client
certificates, explicit proxy settings, local network addresses, and DNS pinning
are unavailable. Unsupported network settings produce an error.

The package store uses a separate `v11-wasm` directory with the same package
file and index formats. It cannot share a live store with native pnpm because
their file locks differ. The WASM store uses SQLite rollback journals and a
process lease. Concurrent
commands sharing a store wait for its owner. A nested pnpm command cannot acquire
the same store while its parent holds it; use a separate store for that command.

Automatic restoration of changed installation metadata after an error is
unavailable because WebContainers cannot securely pin the parent directory.
pnpm reports this limitation instead of restoring through a replaced directory.

WebContainers also lack descriptor-relative directory opens for permission
inheritance. pnpm checks each path component before opening it, so a concurrent
rename or symlink replacement can redirect a permission change between those
operations. Do not run pnpm in a directory tree that an untrusted process can
modify concurrently.

Automatic provenance signing is unavailable in this distribution. Cargo
workspace integration requires the Cargo executable, which is not installed in
WebContainers. Cargo dependency commands fail when pnpm tries to run Cargo for
manifest discovery.

The WebContainer browser network does not support explicit HTTP proxies, custom
TLS trust roots or client identities, disabled TLS verification, or pinned
local addresses. Commands that request these settings fail while creating the
HTTP client, before sending a registry request. A `ca` or `cafile` setting that
yields no certificates adds no trust roots and does not fail.

To update pnpm in a WebContainer, install a newer version of `@pnpm/wasm` with
npm.
