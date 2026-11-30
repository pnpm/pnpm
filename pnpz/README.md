# pnpz

Status: proof of concept. Nothing here is released, and every format and
command may change.

pnpz installs system packages (interpreters, databases, command-line tools)
from the NixOS binary cache into a Nix store, without Nix. It never evaluates
the Nix language: a catalog maps a package name and version to the store paths
nixpkgs built for it.

## Try it

```sh
cargo build -p pnpz
alias pnpz="$PWD/target/debug/pnpz"
pnpz add python@3.12 postgresql@16 jq
pnpz run python3 --version
pnpz shell
```

| Command | Does |
| --- | --- |
| `pnpz add [--dev] <name>[@<version>]...` | Adds packages to `pnpz.yaml`, locks them in `pnpz-lock.yaml`, and installs them. |
| `pnpz install [--frozen]` | Installs what `pnpz.yaml` lists. `--frozen` fails when the lockfile is out of date. |
| `pnpz run <command>...` | Runs a command with the packages on `PATH`, installing them first if needed. |
| `pnpz shell` | Starts `$SHELL` the same way. |
| `pnpz export --tag <name> [<command>...]` | Writes a container image of the packages. See [Images](#images). |

Every command uses the nearest `pnpz.yaml` at or above the current directory.

## The manifest

```yaml
packages:
  - nodejs@22
  - cacert
devPackages:
  - gcc
  - python3
env:
  SSL_CERT_FILE: ${cacert}/etc/ssl/certs/ca-bundle.crt
systems:
  - x86_64-linux
  - aarch64-linux
```

| Key | Holds |
| --- | --- |
| `packages` | What the project needs wherever it runs. An entry is a nixpkgs package as `<name>` or [`<name>@<version>`](#versions), or [a package from an archive](#packages-from-an-archive). |
| `devPackages` | What only development and builds need. `pnpz add --dev` adds here, and an image leaves these out. |
| `env` | Variables for `pnpz run`, `pnpz shell`, and images. `${<package>}` is the store path of that package. A variable that names a package the environment lacks, as `devPackages` are in an image, is not set there. |
| `systems` | The platforms to lock. Without it, the platform of the machine. |

### Versions

- `<name>` is the newest version of the package.
- `<name>@<version>` is that version, or the newest one that continues it.
  `python@3.12` takes a 3.12 patch release, and never 3.120.
- A prerelease is chosen only when nothing else matches. `python@3.15` gives a
  release candidate until 3.15.0 is out.
- A version counts only when the catalog lists its store paths for every
  platform in `systems`.

pnpz picks the version from the list the catalog has of the package. The
catalog does not mark prereleases, so pnpz tells one by a word in the version,
such as `pre`, `rc`, or `beta`, or by a stage in Python's form, such as
`3.15.0a7`.

### Packages from an archive

For software nixpkgs lacks, or a build nixpkgs does not make, an entry names
the archive its publisher releases:

```yaml
packages:
  - name: ffmpeg
    version: 8.1.2-9
    archives:
      x86_64-linux:
        url: https://example.com/ffmpeg-8.1.2-9-linux64.tar.xz
        sha256: ddf8ab73a1865d3ab12ec4b0d26b463014d1935869d05904ca87f05b9d5df6e9
```

| Key | Holds |
| --- | --- |
| `name`, `version` | The store path is named `<name>-<version>`, and `${<name>}` in `env` is that path. |
| `archives` | For each platform, the URL of a tar archive (plain, or compressed with gzip, xz, or zstd) and the SHA-256 of that file, as `sha256sum` prints it. |

- pnpz checks the hash, then unpacks the archive into the store. An archive
  that holds one directory and nothing else becomes the contents of that
  directory.
- The commands in the package's `bin` directory are on `PATH`.
- The store path is the one `nix store add-path --name <name>-<version>` gives
  the same files, so it does not depend on the URL.
- Nothing in the archive is changed. Under `pnpz run`, a program in it that
  was built for another Linux uses that machine's libraries.
- In an image such a program runs only when it needs no library but the C
  library. See [Images](#images).
- `pnpz add` does not write these entries.

## Images

```sh
pnpz export --tag app --copy dist:/app --workdir /app node server.js | podman load
```

The image holds the store paths `packages` need, and nothing from a base
image. It is a `docker-archive`, the format `docker load` takes.

| In the image | Source |
| --- | --- |
| `/nix/store` | One layer for each store path, so that images share the layers of the packages they have in common. |
| `/usr/bin`, and `/bin` as a link to it | A link to each command of `packages`, for programs that look there. `PATH` is `/usr/bin`. |
| `/tmp`, and the users `root` and `nobody` | Always. |
| `/lib64/ld-linux-x86-64.so.2`, or `/lib/ld-linux-aarch64.so.1` | A link to the loader of the newest glibc in the image, for programs that were not built by nixpkgs. They find glibc's libraries and no others. |
| Files of the project | `--copy <source>:<path in the image>`. |
| Variables | `env` of the manifest, then `--env <name>=<value>`. |

- `/bin/sh` and `/usr/bin/env` exist only when a package provides them. `bash`
  and `coreutils` do.
- `--system aarch64-linux` writes the image of another platform that `systems`
  lists. Nothing from the image runs during an export.
- `--output <file>` writes a file. Without it the image goes to standard output.
- The same lockfile and files give the same image, byte for byte.

## Used in this repository

The root [`pnpz.yaml`](../pnpz.yaml) lists PostgreSQL and MySQL.
`just test-pnpr-databases` starts both from the pnpz store and runs pnpr's
database tests against them. It needs Linux, and no Docker.

## How it works

| Step | Source |
| --- | --- |
| Name and version to store paths | The catalog, [`src/catalog.rs`](./crates/pnpz/src/catalog.rs). The proof of concept reads the public Nixhub index, and [picks the version](#versions) itself. |
| Store path to its dependencies | The `.narinfo` documents of the binary cache, followed until the closure is complete. |
| Trust | Each `.narinfo` must carry an ed25519 signature by a trusted key, by default the key of `cache.nixos.org`. The lockfile records each archive's hash. |
| Lockfile | `pnpz-lock.yaml` is JSON with a trailing comma after every entry, the syntax of pnpm's lockfile version 13, read and written by [pnpm's code](../pnpm/crates/lockfile/src/json_document.rs). It is also valid YAML, though PyYAML's default loader rejects its tabs. |
| Download | Archives are decompressed (zstd or xz), unpacked, and hashed in one pass, then moved into the store. |
| Running | Binaries from nixpkgs refer to `/nix/store` by absolute path. See [Where the store lives](#where-the-store-lives). |

The Nix formats are in [`crates/nix-store`](./crates/nix-store): store paths,
Nix base32, NAR archives, `.narinfo` documents, and their signatures.

## Where the store lives

pnpz uses the first of these:

1. The directory `PNPZ_STORE_ROOT` names. It takes the place of `/nix`.
2. `/nix`, when `/nix/store` exists and is writable.
3. `$XDG_DATA_HOME/pnpz/nix`, or `~/.local/share/pnpz/nix`.

A store that is not at `/nix` is mounted there for the command `pnpz run`
starts, in a user and mount namespace of its own. This needs no root and no
setup. It is Linux only, and needs a kernel that lets unprivileged users create
user namespaces.

## Settings

| Environment variable | Default |
| --- | --- |
| `PNPZ_STORE_ROOT` | See [Where the store lives](#where-the-store-lives). |
| `PNPZ_CATALOG_URL` | `https://search.devbox.sh` |
| `PNPZ_CACHE_URL` | `https://cache.nixos.org` |
| `PNPZ_TRUSTED_PUBLIC_KEYS` | The key of `cache.nixos.org`. Space-separated `<name>:<base64 key>` entries. |

## Not done

- macOS. The code compiles for it but was never run there, and needs a `/nix`
  the user created.
- Garbage collection, and any record of which projects use a store path.
- Sharing a store with an installed Nix. A `/nix` that pnpz cannot write to is
  hidden inside `pnpz run` by pnpz's own store.
- Libraries for compiling against. Only a package's default outputs are
  installed, which leaves out the `dev` output that holds headers, and no
  variable points a compiler at them unless `env` sets it.
- Images: pushing to a registry without `podman`, compressed layers, a user
  other than `root`, and labels. The images were loaded with `podman` and read
  with `skopeo` and `crane`, never with Docker.
- Packages from an archive: zip archives, and a download that is the program
  itself. Programs outside the archive's `bin` directory are not on `PATH`.
  A program that needs more than the C library gets no libraries in an image.
- Using the packages outside `pnpz run` and `pnpz shell`, for example from an
  editor, when the store is not at `/nix`.
- Symlinks in the store keep the time they were created at. Nix dates them one
  second after the epoch, like everything else.
- Releases, CI coverage beyond the Rust workspace checks, and documentation.
