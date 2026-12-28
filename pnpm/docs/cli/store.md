---
id: store
title: pnpm store
---

Managing the package store.

## Commands

### status

Checks the packages listed in the current project's lockfile for modifications
in the project or global virtual store. With
[`gitBranchLockfile`](../settings/store.md#gitbranchlockfile) enabled, pnpm
uses the current branch's lockfile and falls back to `pnpm-lock.yaml` if the
branch has no lockfile. On branches configured to
[merge lockfiles](../settings/store.md#mergegitbranchlockfilesbranchpattern),
pnpm uses `pnpm-lock.yaml` and ignores the lockfiles of other branches.

With [`enableGlobalVirtualStore`](../settings/node-modules.md#enableglobalvirtualstore)
enabled, pnpm checks the packages recorded by the last install if that record is
available.

If pnpm finds no lockfile for the project, it checks nothing and returns exit
code 0.

Returns exit code 0 if the content of the package is the same as it was at the
time of unpacking. Otherwise it fails with `ERR_PNPM_MODIFIED_DEPENDENCY` and
lists the modified packages.

If an installed global-store package cannot be located or its project link points
to a different slot, the command fails with
`ERR_PNPM_STORE_STATUS_UNVERIFIABLE`. Run `pnpm install` before checking again.

### add

Functionally equivalent to [`pnpm add`], except this adds new packages to the
store directly without modifying any projects or files outside of the store.

```sh
pnpm store add express@4
```

It also takes package tarballs or directories of tarballs that were downloaded
some other way, searching directories recursively for `.tgz`, `.tar.gz`, and
`.tar` archives. A symlink to an archive is followed wherever it points. A
symlinked directory is searched only if it points inside the directory. This
prepares the store for an install without network access, such as a sandboxed build that downloads its sources ahead of time:

```sh
pnpm store add ./tarballs
pnpm install --offline --frozen-lockfile
```

If a tarball fails to fetch or extract, the warning identifies the archive and
gives the cause. With `--reporter=ndjson`, the warning includes a `tarball` field.

An install takes a package from such a tarball when its lockfile entry pins
that tarball. The entry's `integrity` can be the tarball's sha512 or sha1, or the
hash of the uncompressed tar inside it, which
[`lockfile.integrityTarget: tar`](../settings/store.md#lockfileintegritytarget)
records.

Run `pnpm store add` in the project it prepares the store for. It then reads the
project's lockfile and prepares each tarball for every entry that pins it. This
covers a dependency on a tarball URL, a package from a
[named registry](../package-sources.md#named-registries), and a dependency on a
git host such as GitHub when its entry records an `integrity`. Outside a project,
a tarball only serves registry entries that name the package and version in its
`package.json`.

[`pnpm add`]: ./add.md

### prune

Removes _unreferenced packages_ from the store.

Unreferenced packages are packages that are not used by any projects on the
system. Packages can become unreferenced after most installation operations, for
instance when dependencies are made redundant.

For example, during `pnpm install`, package `foo@1.0.0` is updated to
`foo@1.0.1`. pnpm will keep `foo@1.0.0` in the store, as it does not
automatically remove packages. If package `foo@1.0.0` is not used by any other
project on the system, it becomes unreferenced. Running `pnpm store prune` would
remove `foo@1.0.0` from the store.

Running `pnpm store prune` is not harmful and has no side effects on your
projects. If future installations require removed packages, pnpm will download
them again.

It is best practice to run `pnpm store prune` occasionally to clean up the
store, but not too frequently. Sometimes, unreferenced packages become required
again. This could occur when switching branches and installing older
dependencies, in which case pnpm would need to re-download all removed packages,
briefly slowing down the installation process.

Before pruning the store, pnpm deletes the expired entries of the `pnx` cache
(see [`dlxCacheMaxAge`](../settings/node-modules.md#dlxcachemaxage)), because
they hold hard links into the store.

`pnpm store prune` also removes the package metadata cache: the `metadata*`
directories in the cache directory and in its versioned subdirectories, such as
`v12/metadata`. Other caches in the cache directory are kept. The next install
downloads the metadata again.

After pruning, pnpm displays the total size of removed files.

If pnpm cannot decode a package index entry, it keeps the entry and reports the
number of undecodable entries in the summary. Pruning continues for other entries.
Keeping an index entry does not preserve its unreferenced files. A later install
downloads the package again if it cannot reuse the stored files.

`pnpm store prune` keeps the wheels and source distributions that the
`pylock.toml` of each registered Python project pins, so a later
`pnpm install --offline` can recreate its environment. Unless `frozenStore`
is enabled, an install tries to register each Python project that has an
environment, even one whose store is inside it. A failed registration does
not fail the install. A project installed by an earlier pnpm version is not
registered until it is installed again. Pruning stops if a registered
project's `pylock.toml` cannot be parsed.

Since v12.25.0, `pnpm store prune` removes the Python environments in the store
that no project uses. A project keeps the environment its `.venv` links to. If
the project directory no longer exists, pnpm keeps its newest environment, since
a moved project still links to it. Environments created by an earlier pnpm
version are kept until the project is installed again.

Since v12.25.0, `pnpm store prune` also removes the Cargo crates in the store
that no Cargo workspace links. Unless `frozenStore` is enabled, an install
registers each Cargo workspace in the store. Only crates that pnpm added to the
store since v12.25.0 are removed, because a workspace installed by an earlier
pnpm version may still link the others. A workspace keeps every crate it has
linked, including the crates its `Cargo.lock` no longer uses.

`pnpm store prune` also removes builds of `crate:` development dependencies that
no writable install used since the previous prune, along with older build
generations that `pnpm install --force` left behind. Installs with
`frozenStore` do not record usage, so a subsequent writable prune can remove a
build that only frozen installs reused.

`pnpm store prune` fails with `ERR_PNPM_FROZEN_STORE_WRITE` when
[`frozenStore`](../settings/store.md#frozenstore) is enabled.

Since v12.7.0, `pnpm store prune` also removes private copies of pnpm or a
runtime that a killed pnpm process left behind. pnpm makes such a copy when a
project pins a version that another pnpm process is installing at that moment.

Since v12.30.0, `pnpm store prune` also removes the package manager versions
that no pnpm ran since the previous prune, unless a command still runs on
them. pnpm downloads a version that a project pins into
`<PNPM_HOME>/package-manager-store`. A removed version is
downloaded again the next time a project uses it. Runs with `frozenStore`
do not count as uses. Neither do runs started by pnpm versions older than
v12.30.0, so the first prune after an upgrade can remove a version that only
an older pnpm ran.

Installs wait until a running `pnpm store prune` finishes. Since v12.32.0, pnpm
prints a warning when that takes longer than a few seconds, and a project that
pins an installed pnpm version starts it without waiting for the prune of the
project store.

`pnpm install` registers the project in the `projects` directory of the store, `"$(pnpm store path)/projects"`, with or without the global virtual store. Each entry is a symlink to the project directory, so `ls -l "$(pnpm store path)/projects"` lists the projects that use a store.

Without the global virtual store, an install with `--frozen-store` or `enableModulesDir: false` does not write the registry. Neither do `--lockfile-only` and `--dry-run` installs.

`pnpm store prune` removes the directory-clone cache used by local installs on macOS. Installed packages remain available, and later installs recreate the cache as needed. The cache requires the store and project to be on the same volume. A frozen store uses per-file imports when its cache is missing.

When the [global virtual store] is enabled, `pnpm store prune` also performs mark-and-sweep garbage collection on its `links/` directory. It walks the registered projects to find the packages still in use and removes the rest, including every package once all registered projects are deleted. If the store has no `projects` directory, prune leaves `links/` unchanged. An install that uses the global virtual store fails if it cannot register the project, unless the store is frozen.

Pruning stops if a dependency link cannot be read.

[global virtual store]: ../settings/node-modules.md#enableglobalvirtualstore

### path

Returns the path to the active store directory.
