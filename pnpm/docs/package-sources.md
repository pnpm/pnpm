---
id: package-sources
title: Supported package sources
---

pnpm supports installing packages from various sources. These sources are divided into two categories: **trusted sources** and **exotic sources**.

Exotic sources (like Git repositories or direct tarball URLs) can introduce supply chain risks when used by transitive dependencies. You can prevent transitive dependencies from using exotic sources by setting [`blockExoticSubdeps`] to `true`.

[`blockExoticSubdeps`]: ./settings/dependency-resolution.md#blockexoticsubdeps

## Trusted sources

Trusted sources are considered safe for both direct and transitive dependencies.

### npm registry

`pnpm add package-name` will install the latest version of `package-name` from
the [npm registry](https://www.npmjs.com/) by default.

If executed in a workspace, the command will first try to check whether other
projects in the workspace use the specified package. If so, the already used version range
will be installed.

You may also install packages by:

* tag: `pnpm add express@nightly`
* version: `pnpm add express@1.0.0`
* version range: `pnpm add express@2 react@">=0.1.0 <0.2.0"`

### JSR registry

To install packages from the [JSR](https://jsr.io/) registry, use the `jsr:` protocol prefix:

```sh
pnpm add jsr:@hono/hono
pnpm add jsr:@hono/hono@4
pnpm add jsr:@hono/hono@latest
```

This works just like installing from npm, but tells pnpm to resolve the package through JSR instead.

### crates.io and PyPI

Added in: v12.4.0 (pnpm v12 only)

A `crate:` or `pypi:` prefix asks for a package of another ecosystem, once that ecosystem is enabled in `pnpm-workspace.yaml`:

```sh
pnpm add crate:serde
pnpm add pypi:httpx
```

Such a dependency is recorded in that ecosystem's own manifest and lockfile, not in `package.json` or `pnpm-lock.yaml`. See [Cargo dependencies](./cargo.md) and [Python dependencies](./python.md).

### Provisioned tools

Added in: v12.13.0 (pnpm v12 only)

The `tool:` protocol asks for a tool pnpm downloads from the tool's own releases instead of from npm: Node.js, Bun, Deno, Yarn, and rustup.

```sh
pnpm add node@tool:24
pnpm add bun@tool:1.3.0
pnpm add -D rustup
pnx node@tool:22 --version
pnx yarn@tool:4 --version
```

`yarn@tool:<version>` picks Yarn from wherever that line is published, like `yarn@<version>` does. `rustup@tool:<version>` downloads rustup from the Rust distribution server, or from [`tools.rust.mirror`](./settings/cli.md#tools), and sets `RUSTUP_HOME` to the pnpm store's `rustup/home` when running through pnpm unless `RUSTUP_HOME` is already set.

`runtime:` is an alias of `tool:` and keeps working everywhere it worked before. `pnpm-lock.yaml` still records these entries with `runtime:`, such as `node@runtime:24.6.0`, so lockfiles stay readable by earlier pnpm versions.

### Tools from their publishers

Added in: v12.26.0 (pnpm v12 only)

The `aqua:` protocol installs a command-line tool from the archive its publisher releases, such as jq, ripgrep, or the GitHub CLI. The tool is named as in the [aqua registry](https://github.com/aquaproj/aqua-registry), which records where each tool's releases are and which file belongs to which platform.

```sh
pnpm add aqua:jqlang/jq
pnpm add gh@aqua:cli/cli@2
pnx aqua:BurntSushi/ripgrep --version
```

```json title="package.json"
{
  "devDependencies": {
    "jq": "aqua:jqlang/jq@^1.8.2",
    "gh": "aqua:cli/cli@^2.106.0"
  }
}
```

The entry has the form `"<alias>": "aqua:<name>@<selector>"`:

* `<name>` is the tool's name in the registry, which is usually `<owner>/<repository>`.
* `<selector>` is a semver range, a version, or a release tag. Without one, pnpm takes the newest stable release.
* `<alias>` is the name of the dependency. Without one, `pnpm add` uses the last part of the tool's name: `jq` for `jqlang/jq`.

`pnpm install` links the tool's commands into `node_modules/.bin`. The commands come from the registry and not from the alias: `cli/cli` provides `gh`, whatever it is listed as. `pnpm add aqua:cli/cli` lists it as `cli`, and `pnpm add gh@aqua:cli/cli` as `gh`.

On Windows, a command whose file is an `.exe` also gets `<command>.exe` in `node_modules/.bin`, beside its `.cmd` shim. Cargo can run it as a subcommand and rustc as a linker or a wrapper. The same holds for the commands of npm packages. The `.exe` of a command that ships other files is a hard link of pnpm, which runs the command from its own directory. pnpm leaves that `.exe` out when the project is on another drive than pnpm. An install through `@pnpm/napi` adds no `.exe`.

A tool can only be a development dependency:

* `pnpm add` writes it to `devDependencies` without `-D`, and fails with `--save-prod`, `--save-optional`, or `--save-peer`.
* A tool listed in `dependencies`, `optionalDependencies`, or `peerDependencies` fails the install. So does one in the manifest of a dependency.

An install fails when the tool has no download for the platform pnpm runs on. To skip the tool on such a platform, set [`dependenciesMeta.<alias>.optional`](./package_json.md#dependenciesmetaoptional) to `true`.

`pnpm-lock.yaml` records the tool as `<name>@aqua:<registry name>@<version>`, such as `jq@aqua:jqlang/jq@1.8.2`, with the download URL and the checksum for every platform its release has a file for. An install from the lockfile makes no request to the registry or to GitHub's API.

* The checksum is the one GitHub reports for the file. When GitHub reports none, pnpm downloads each distinct file it needs to lock and computes its checksum. Use [`supportedArchitectures.resolve`](./settings/dependency-resolution.md#lockfile-coverage-and-local-downloads) to limit the platforms it locks.
* [`minimumReleaseAge`](./settings/dependency-resolution.md#minimumreleaseage) applies to the tool's release, and to the release of the registry that pnpm reads.

[`pnpm update --latest`](./cli/update.md#--latest--l) moves the selector to the newest stable release and keeps its range operator, such as `^1.8.2` to `^1.9.0`. A selector that names a prerelease newer than the stable release keeps it.

[`pnpm add -g`](./global-packages.md#tools-from-their-publishers) installs a tool globally.

Resolving a tool asks GitHub's API for the tool's releases. GitHub allows 60 such requests an hour from one address without a credential. pnpm sends the token in `GH_TOKEN`, or else `GITHUB_TOKEN`, when one is set.

pnpm installs a tool that is released as a program on its own, as a gzip-compressed program (`.gz`), or as a `.tar.gz`, `.tar.xz`, `.tar.zst`, or `.zip` archive. A tool the registry builds from source, or one released in another format, fails with an error that names the reason. A `.tar.zst` archive may use a zstd window of up to 128 MiB, the most that `zstd --long=27` uses. The [WebAssembly distribution](./webcontainers.md) does not install `.tar.zst` archives.

A link in a tool's archive is installed as a copy of the file or directory it points to. pnpm leaves out a link that points outside the archive, points to nothing in it, or loops. An archive whose links reach more files than it has files and links fails to install.

### Tools from GitHub releases

The `gh-release:` protocol installs a command-line tool from the assets of a GitHub repository's releases, when the aqua registry has no entry for it.

```sh
pnpm add cargo-insta@gh-release:mitsuhiko/insta
```

```json title="package.json"
{
  "devDependencies": {
    "cargo-insta": "gh-release:mitsuhiko/insta@^1.43",
    "wasm-pack": "gh-release:rustwasm/wasm-pack@^0.15"
  }
}
```

The entry has the form `"<tool>": "gh-release:<owner>/<repository>@<selector>"`. The dependency's name is the tool's name, as an npm dependency is named after its package. The selector is the same as for `aqua:`.

pnpm picks the asset of each platform by its file name:

* The name has to say the system (`linux`, `darwin`, `apple`, `macos`, `windows`, or `msvc`) and the architecture (`x86_64`, `amd64`, `x64`, `aarch64`, or `arm64`). A macOS build named `universal` or `all` serves both architectures.
* Checksums, signatures, installers, and source archives are skipped.
* If several assets fit one platform, pnpm prefers those whose names start with the tool's name followed by the platform or a version. A repository that releases several tools, such as `cargo-dylint-<platform>.tar.gz` and `dylint-link-<platform>.tar.gz`, can then be installed once per tool, under each tool's name.
* pnpm takes a `.tar.zst` asset for a platform only when no asset in another format fits it, unless [`ghReleaseTools`](./settings/dependency-resolution.md#ghreleasetools) sets `format: tar.zst`.
* Of the assets left for a platform on Linux, pnpm prefers a `musl` build to a `gnu` one, since a musl build runs on any C library.
* If several assets fit one platform equally well, pnpm leaves that platform out of the lockfile. If it is the platform pnpm runs on, the install fails and lists the assets.

The tool's command is its name. pnpm downloads each platform's archive to find the program for it: the file named after the tool, or else the only program in the archive. A program released on its own is the command.

When pnpm picks the wrong asset or command, or cannot pick one, name them in [`ghReleaseTools`](./settings/dependency-resolution.md#ghreleasetools).

Everything else works as for `aqua:`. The tool can only be a development dependency, and `pnpm-lock.yaml` records each platform's download URL, checksum, and program path, such as under `cargo-insta@gh-release:mitsuhiko/insta@1.49.0`. pnpm checks each download against the checksum GitHub reports for it. When GitHub reports none, pnpm records the checksum of its first download.

Added in: v12.27.0

### Tools built from crates

Added in: v12.29.0 (pnpm v12 only)

A `crate:` entry of `devDependencies` builds the executables of a crate from its sources and links them into `node_modules/.bin`:

```json title="package.json"
{
  "devDependencies": {
    "cargo-nextest": "crate:cargo-nextest@0.9.100"
  }
}
```

The entry has the form `"<alias>": "crate:<name>@<requirement>"`. `<requirement>` is a Cargo version requirement. A complete version, such as `0.9.100`, selects that release alone, as `cargo install` does. Without a requirement, pnpm takes the newest stable release. pnpm skips releases younger than [`minimumReleaseAge`](./settings/dependency-resolution.md#minimumreleaseage). The crate is not added to `Cargo.toml`, and `cargo.enabled` does not need to be set. [`pnpm add crate:<name>`](./cargo.md#adding-a-crate) adds a crate to `Cargo.toml`, so write the entry into `package.json` yourself.

pnpm builds the crate with the `Cargo.lock` it is published with, as `cargo install --locked` does. A crate published without a `Cargo.lock` fails the install.

* The build runs the build scripts and procedural macros of the crate and of everything it depends on. pnpm builds the crate only when [`allowBuilds`](./settings/build.md#allowbuilds) approves `crate:<name>` for every version, such as `crate:cargo-nextest`, or `<name>@crate:<version>` for one, such as `cargo-nextest@crate:0.9.100`, and refuses with `ignoreScripts`. An approval of an npm package of the same name does not approve the crate. [`dangerouslyAllowAllBuilds`](./settings/build.md#dangerouslyallowallbuilds) approves every crate that no rule denies. `ignoreScripts` also refuses a build that an earlier install left in the store.
* The crate can only be a development dependency, like an [`aqua:` tool](#tools-from-their-publishers).
* The build uses the stable Rust toolchain, which pnpm installs unless [`runtimeOnFail`](./settings/cli.md#runtimeonfail) leaves it to rustup.
* A `"rustup": "tool:*"` entry in `devDependencies` links the `rustup` command only. It does not put rustup's `cargo` and `rustc` proxies on `PATH`, so a crate tool that picks a toolchain through them, such as `cargo-dylint`, still uses the rustup installed on the system. The `,rustup` group form, which provides the proxies, is only for [`pnpm add -g`](./global-packages.md#running-a-crate-with-rustup).

`pnpm-lock.yaml` records the crate as `<name>@crate:<version>`, such as `cargo-nextest@crate:0.9.100`, with the checksum of its archive. The archive holds the published `Cargo.lock`, which lists the checksum of every crate the build compiles, so the checksum in `pnpm-lock.yaml` pins them all. An install from the lockfile reads no index file and checks each archive against its checksum. It works with `--offline` once the store holds the build, or the archives and the Rust toolchain.

[`pnpm outdated`](./cli/outdated.md) lists newer releases of the crate, and [`pnpm update --latest`](./cli/update.md#--latest--l) moves its requirement to the newest stable release and keeps its operator. A complete version stays exact.

pnpm keeps each build in the store, so another project that installs the same release links it without building again. `pnpm install --force` builds it again, and [`frozenStore`](./settings/store.md#frozenstore) fails the install when the store does not hold the build.

### Named registries

A [named registry](./settings/dependency-resolution.md#namedregistries) alias resolves a package against a specific registry, regardless of the default one:

```sh
pnpm add work:@corp/lib@^2.0.0
pnpm add gh:@my-org/private-pkg
pnpm add npmjs:left-pad
```

`gh:` (GitHub Packages) and `npmjs:` (the public npm registry) work without configuration. Any other alias must be mapped under [`namedRegistries`](./settings/dependency-resolution.md#namedregistries) in `pnpm-workspace.yaml` or in the [global configuration file](./cli/config.md) (`config.yaml`).

### Workspace

When adding dependencies and working within a [workspace], packages
will be installed from the configured sources, depending on whether or not
[`linkWorkspacePackages`] is set, and use of the
[`workspace: range protocol`].

[workspace]: ./workspaces.md
[`linkWorkspacePackages`]: ./workspaces.md#linkworkspacepackages
[`workspace: range protocol`]: ./workspaces.md#workspace-protocol-workspace

### Local file system

There are two ways to install from the local file system:

1. from a tarball file (`.tar`, `.tar.gz`, or `.tgz`)
2. from a directory

Examples:

```sh
pnpm add ./package.tar.gz
pnpm add ./some-directory
```

`pnpm add ./some-directory` records the dependency with the `link:` protocol.
pnpm creates a symlink in the current project's `node_modules`, so it is the
same as running `pnpm link`.

To install a directory as a package instead, use the `file:` protocol, for
example `pnpm add file:./some-directory`. pnpm copies the directory into the
virtual store and installs its dependencies.

## Exotic sources

Exotic sources are useful for development but may pose supply chain risks when used by transitive dependencies.

### Remote tarball

pnpm sends registry credentials for tarball downloads over HTTPS or loopback HTTP. A redirect receives credentials only within the configured registry path on the same origin.

For a remote HTTP registry, declare its HTTP URL in your global `config.yaml` or user-level `.npmrc`. This permits pnpm to send matching credentials in cleartext for package tarballs under that URL. If the project overrides your proxy settings, pnpm withholds those credentials.

The argument must be a fetchable URL starting with "http://" or "https://".

Example:

```sh
pnpm add https://github.com/indexzero/forever/tarball/v0.5.6
```

### Git repository

```sh
pnpm add <git remote url>
```

Installs the package from the Git repository at the given URL. Depending on the repository, pnpm either downloads a source archive from the Git host or clones the repository with Git. See [how Git dependencies are resolved](#how-git-dependencies-are-resolved).

You may install packages from Git by:

* Latest commit from default branch:
```sh
pnpm add kevva/is-positive
```
* Git commit hash:
```sh
pnpm add kevva/is-positive#97edff6f525f192a3f83cea1944765f769ae2678
```
* Git branch:
```sh
pnpm add kevva/is-positive#master
```
* Git branch relative to refs:
```sh
pnpm add zkochan/is-negative#heads/canary
```
* Git tag:
```sh
pnpm add zkochan/is-negative#2.0.1
```
* V-prefixed Git tag:
```sh
pnpm add andreineculau/npm-publish-git#v0.0.7
```

#### Install from a Git repository using semver

You can specify version (range) to install using the `semver:` parameter. For example:

* Strict semver:
```sh
pnpm add zkochan/is-negative#semver:1.0.0
```
* V-prefixed strict semver:
```sh
pnpm add andreineculau/npm-publish-git#semver:v0.0.7
```
* Semver version range:
```sh
pnpm add kevva/is-positive#semver:^2.0.0
```
* V-prefixed semver version range:
```sh
pnpm add andreineculau/npm-publish-git#semver:<=v0.0.7
```

#### Install from a subdirectory of a Git repository

You may also install just a subdirectory from a Git-hosted monorepo using the `path:` parameter. For instance:

```sh
pnpm add RexSkz/test-git-subfolder-fetch#path:/packages/simple-react-app
```

#### Install from a Git repository via a full URL

If you want to be more explicit or are using alternative Git hosting, you might want to spell out full Git URL:

```sh
# git+ssh
pnpm add git+ssh://git@github.com:zkochan/is-negative.git#2.0.1

# https
pnpm add https://github.com/zkochan/is-negative.git#2.0.1
```

#### Install from a Git repository using hosting providers shorthand

You can use a protocol shorthand `[provider]:` for certain Git providers:

```sh
pnpm add github:zkochan/is-negative
pnpm add bitbucket:pnpmjs/git-resolver
pnpm add gitlab:pnpm/git-resolver
pnpm add gist:106cfef49f8476b753a9cbbf9c65aff1
```

If `[provider]:` is omitted, it defaults to `github:`.

#### Install from a Git repository combining different parameters

It is possible to combine multiple parameters by separating them with `&`. This can be useful for forks of monorepos:

```sh
pnpm add RexSkz/test-git-subdir-fetch.git#beta\&path:/packages/simple-react-app
```

Installs from the `beta` branch and only the subdirectory at `/packages/simple-react-app`.

pnpm also accepts npm's syntax, which separates the parameters with `::`:

```sh
pnpm add RexSkz/test-git-subdir-fetch.git#beta::path:packages/simple-react-app
```

#### How Git dependencies are resolved

Added in: v12.0.0 (pnpm v12 only)

For repositories on GitHub, GitLab, Bitbucket, and GitHub Gist, the specifier is an **identity**, not a choice of transport. All of the following name the same dependency and resolve identically:

```text
kevva/is-positive
github:kevva/is-positive
git+https://github.com/kevva/is-positive.git
https://github.com/kevva/is-positive.git
git+ssh://git@github.com/kevva/is-positive.git
```

Each resolves through the host's canonical HTTPS URL, and the lockfile records one of two shapes:

* the **host's source archive**, a plain tarball download. This is recorded only when an anonymous request for that exact archive URL succeeds, so a recorded archive URL is fetchable by construction.
* otherwise a **`git` resolution over the canonical HTTPS URL**, which every machine that has access to the repository can fetch.

pnpm never records an SSH URL for these hosts. Which transport a given machine uses to reach the host is that machine's Git configuration, not a property of the project.

##### Using SSH for private repositories

Configure the rewrite in Git itself, on the machine:

```sh
git config --global url."git@github.com:".insteadOf https://github.com/
```

pnpm shells out to `git`, so the rewrite applies to all of pnpm's Git operations automatically. The same holds on CI: give the runner an SSH key and this rewrite, or an HTTPS credential helper. The lockfile is identical either way.

##### Repositories on other hosts

A URL that does not point at a known host (a self-hosted GitLab, Gitea, or any internal Git server) is kept exactly as written, transport included. For those, the URL *is* the identity. URLs with credentials embedded in them are also kept verbatim, and never resolve to a host archive.

:::info

Existing lockfile entries are left untouched. The rules above apply when an entry is added or re-resolved, and `pnpm update <package>` re-records an SSH URL over HTTPS.

:::

#### How a Git dependency is built

Added in: v12.0.0-rc.6 (pnpm v12 only)

A Git-hosted dependency that ships sources rather than a built package has to be prepared (its dependencies installed and its build script run) before it can be installed. pnpm prepares it with the package manager the dependency asks for. See [Preparing a git-hosted dependency](./package-managers.md#preparing-a-git-hosted-dependency).
