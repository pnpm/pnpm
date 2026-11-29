---
id: global-virtual-store
title: Global Virtual Store
---

By default, pnpm creates a `.pnpm` directory inside each project's `node_modules`. This is the "virtual store". It contains hardlinks to files in the [content-addressable store](./settings/store.md#storedir). Every project gets its own projection of this virtual store: pnpm hardlinks files from the content-addressable store into the `.pnpm` directory structure. The actual file contents exist only once on disk, but the directory structure is recreated for each project so that Node.js's module resolution algorithm can find the right dependencies for each package.

The **global virtual store** (`virtualStoreType: global`) changes this. Instead of each project having its own virtual store in `node_modules/.pnpm`, pnpm maintains a single shared virtual store (located at `<store-path>/links/`, run `pnpm store path` to find `<store-path>`, or at [`virtualStoreDir`](./settings/node-modules.md#virtualstoredir) when it is set). Each project's `node_modules` contains only symlinks pointing into this shared location.

## Default behavior vs global virtual store

### Default (per-project virtual store)

```text
project-a/
└── node_modules/
    ├── lodash → .pnpm/lodash@4.17.21/node_modules/lodash
    └── .pnpm/
        └── lodash@4.17.21/
            └── node_modules/
                └── lodash/            ← hardlinks to content-addressable store
project-b/
└── node_modules/
    ├── lodash → .pnpm/lodash@4.17.21/node_modules/lodash
    └── .pnpm/
        └── lodash@4.17.21/
            └── node_modules/
                └── lodash/            ← same hardlinks, duplicated directory structure
```

Each project has its own `.pnpm` with hardlinks. The file contents aren't duplicated on disk (hardlinks share inodes), but the directory structure is. With large monorepos or many parallel checkouts, the time spent creating thousands of hardlinks during `pnpm install` adds up.

### With global virtual store

```text
project-a/
└── node_modules/
    └── lodash → <global-store>/links/@/lodash/4.17.21/<hash>/node_modules/lodash
project-b/
└── node_modules/
    └── lodash → <global-store>/links/@/lodash/4.17.21/<hash>/node_modules/lodash  ← same target
```

Both projects symlink directly to the same location in the global virtual store. No packages are linked into a per-project `.pnpm` directory: each project's `node_modules/.pnpm` holds only its current lockfile and hidden hoisted dependencies. The global virtual store itself contains the hardlinks to the content-addressable store, but that happens only once per dependency graph (more on that below), not per project.

## How package identity works

In the global virtual store, each package directory is named by the hash of its dependency graph. Two projects that use `lodash@4.17.21` with the same transitive dependency tree will point to the exact same directory. If the dependency trees differ (e.g., different peer dependencies), pnpm creates separate entries. This is conceptually similar to how [NixOS manages packages](https://nixos.org/guides/how-nix-works/) using dependency graph hashes.

Each checkout gets its own directory for an injected workspace package or a local directory dependency. Packages that depend on it, directly or transitively, also get checkout-specific directories so their links resolve within that checkout.

Bin shims inside the shared store use its physical path. You can point multiple checkouts at the same store through a relative path or a symlink.

## When to use it

The global virtual store is most useful when you have multiple checkouts of the same project on disk. For example, when using [git worktrees for multi-agent development](./git-worktrees.md). In that scenario, each worktree gets a nearly free `node_modules` because all the real package content already exists in the shared store.

It also speeds up installations across unrelated projects on the same machine, since any package version that's already been installed by any project is available instantly.

## Limitations

- **CI environments**: In CI, caches are typically absent, so there's no warm global store to benefit from. The global virtual store is generally not useful in CI.
- **Shared trust domain**: The global virtual store and the content-addressable store are shared writable state. Use them only for projects, users, and jobs that trust each other, and protect the store path with filesystem permissions.
- **ESM hoisting**: pnpm uses the `NODE_PATH` environment variable to support hoisted dependencies with the global virtual store, and Node.js does not respect `NODE_PATH` for ESM imports. Every process pnpm spawns for the project (`pnpm run`, `pnpm exec`, and lifecycle scripts) also gets a `NODE_OPTIONS` `--import` flag registering a resolve hook that restores those lookups, so a dependency importing a package it does not declare resolves under ESM too ([#9618](https://github.com/pnpm/pnpm/issues/9618)). See the [global virtual store settings](./settings/node-modules.md#enableglobalvirtualstore) for how to resolve these imports when starting `node` outside pnpm or setting `extendNodePath` to `false`.
- **TypeScript resolution**: TypeScript uses its own module resolver and does not consult `NODE_PATH` or Node.js resolve hooks. If an installed package imports an undeclared dependency, even a type check run through `pnpm exec` can fail with `TS2307` ("Cannot find module"). In `pnpm-workspace.yaml`, use [packageExtensions](./settings/dependency-resolution.md#packageextensions) to add the missing package to the importing package's `dependencies`, then run `pnpm install` again.

:::note

The global virtual store is currently disabled by default for project installs and marked as experimental, as some tools may not work correctly with symlinked `node_modules`. You need to explicitly set `virtualStoreType: global` in `pnpm-workspace.yaml` to use it for project installs. It is enabled by default for globally installed packages. [`pnx`](./cli/pnx.md) does not use it: each `pnx` cache entry keeps its own virtual store. The goal is to enable it by default for all installations in a future version.

:::

## Global packages

Global installs (`pnpm add -g`) use the global virtual store by default. See [Global Packages](./global-packages.md) for the full guide, including isolated installations and the binaries location.

## Configuration

See the [`virtualStoreType`](./settings/node-modules.md#virtualstoretype) setting reference for all configuration details. [`enableGlobalVirtualStore: true`](./settings/node-modules.md#enableglobalvirtualstore) is equivalent to `virtualStoreType: global`.
