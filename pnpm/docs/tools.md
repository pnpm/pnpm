---
id: tools
title: Tools
---

Besides npm packages, pnpm installs runtimes and command-line tools. A tool is declared in `package.json` and pinned in `pnpm-lock.yaml`.

| Protocol | Installs |
|---|---|
| [`tool:`](#provisioned-tools) | Node.js, Bun, Deno, Yarn, and rustup |
| [`aqua:`](#tools-from-their-publishers) | a tool listed in the aqua registry, from the archive its publisher releases |
| [`gh-release:`](#tools-from-github-releases) | a tool from the release assets of a GitHub repository |
| [`crate:`](#tools-built-from-crates) | the executables of a crate, built from its sources |
| [`pypi:`](#tools-from-python-distributions) | the commands of a Python distribution, in an environment of its own |

An npm package that a project only runs, such as a linter or a bundler's CLI, can be [installed as a tool](#npm-packages-as-tools) too.

See also:

* [Other package managers](./package-managers.md) for npm, Yarn, and Bun as a project's package manager.
* [Rust toolchain](./cargo.md#rust-toolchain) for the toolchain a `rust-toolchain.toml` names.
* [`pnpm runtime`](./cli/runtime.md) and [`pnpm shim`](./cli/shim.md) for choosing a runtime per project.

## How a tool is installed

A tool is an entry of `devDependencies` whose commands the project runs but whose code it never imports. pnpm installs it apart from the project's other dependencies:

* `pnpm install` links the tool's commands into `node_modules/.bin`. The project gets no `node_modules/<name>` for the tool, so its code cannot import the tool.
* Nothing the tool depends on is [hoisted](./settings/node-modules.md#hoistpattern).
* The tool and its dependencies are in the [global virtual store](./global-virtual-store.md), whatever the [`virtualStoreType`](./settings/node-modules.md#virtualstoretype). Projects that install the same tool share one copy. They are in the project's `node_modules/.pnpm` instead:
  * under [`frozenStore`](./settings/store.md#frozenstore);
  * under [`symlink: false`](./settings/node-modules.md#symlink), except for a runtime;
  * for a [patched](./cli/patch.md) runtime, and for a tool that depends on one.
* The [`hoisted`](./settings/node-modules.md#nodelinker) linker installs a tool like any other dependency.

Runtimes and [provisioned tools](#provisioned-tools) are tools in every dependency field. `crate:`, `pypi:`, `aqua:`, and `gh-release:` entries of `devDependencies` are tools. An npm package is a tool when [`dependenciesMeta.<name>.tool`](./package_json.md#dependenciesmetatool) is `true`.

## npm packages as tools

Added in: v12.30.0

Mark an entry of `devDependencies` as a tool with `dependenciesMeta`:

```json title="package.json"
{
  "devDependencies": {
    "turbo": "^2.3.0"
  },
  "dependenciesMeta": {
    "turbo": {
      "tool": true
    }
  }
}
```

[`pnpm add --save-tool`](./cli/add.md#--save-tool) writes both:

```sh
pnpm add --save-tool turbo
```

`pnpm add` keeps the flag when it updates the tool. Adding the package to another group, such as with `--save-prod`, turns it into a regular dependency.

An install fails when the tool:

* is listed in `dependencies` or `optionalDependencies`. A tool can only be a development dependency.
* is a `link:` dependency. A tool is installed from a package, not linked from a directory.
* takes a peer dependency from the project's own dependencies. pnpm installs the tool apart from the project, so the project cannot provide its peers. A peer that the tool's own dependencies provide, or that [`autoInstallPeers`](./settings/peer-dependencies.md#autoinstallpeers) installs for it, is fine. Install a tool that needs the project's packages as a regular dependency.
* is a peer dependency of another package of the project. A package that other packages take as a peer, such as `typescript` for a TypeScript plugin, cannot be a tool. This applies to npm packages marked as tools. A package can take a runtime, or a `crate:`, `pypi:`, `aqua:`, or `gh-release:` tool, as a peer dependency. See [building a dependency with a project's own tools](#building-a-dependency-with-a-projects-own-tools).

A package that the project's code or configuration imports is not a tool. For example, `eslint` is not a tool in a project whose `eslint.config.js` imports it, and neither is `vitest` when `vitest.config.ts` imports `vitest/config`.

## Provisioned tools

Added in: v12.13.0

The `tool:` protocol asks for a tool pnpm downloads from the tool's own releases instead of from npm: Node.js, Bun, Deno, Yarn, and rustup.

```sh
pnpm add node@tool:24
pnpm add bun@tool:1.3.0
pnpm add -D rustup
pnx node@tool:22 --version
pnx yarn@tool:4 --version
```

`yarn@tool:<version>` picks Yarn from wherever that line is published, like `yarn@<version>` does. `rustup@tool:<version>` downloads rustup from the Rust distribution server, or from [`tools.rust.mirror`](./settings/cli.md#tools), and sets `RUSTUP_HOME` to the pnpm store's `rustup/home` when running through pnpm unless `RUSTUP_HOME` is already set.

`runtime:` is an alias of `tool:` and keeps working everywhere it worked before. `pnpm-lock.yaml` still records these entries with `runtime:`, such as `node@runtime:24.6.0`, so lockfiles stay readable by earlier pnpm versions. The experimental [`v13` lockfile format](./settings/store.md#lockfileformat) records them with `tool:`.

## Tools from their publishers

Added in: v12.26.0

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

`pnpm install` links the tool's commands into `node_modules/.bin`, as for [every tool](#how-a-tool-is-installed). The commands come from the registry and not from the alias: `cli/cli` provides `gh`, whatever it is listed as. `pnpm add aqua:cli/cli` lists it as `cli`, and `pnpm add gh@aqua:cli/cli` as `gh`.

On Windows, a command whose file is an `.exe` also gets `<command>.exe` in `node_modules/.bin`, beside its `.cmd` shim. Cargo can run it as a subcommand and rustc as a linker or a wrapper. The same holds for the commands of npm packages. The `.exe` of a command that ships other files is a hard link of pnpm, which runs the command from its own directory. pnpm leaves that `.exe` out when the project is on another drive than pnpm. An install through `@pnpm/napi` adds no `.exe`.

A tool can only be a development dependency:

* `pnpm add` writes it to `devDependencies` without `-D`, and fails with `--save-prod`, `--save-optional`, or `--save-peer`.
* A tool listed in `dependencies`, `optionalDependencies`, or `peerDependencies` fails the install. So does one in the manifest of a dependency.

An install fails when the tool has no download for the platform pnpm runs on. To skip the tool on such a platform, set [`dependenciesMeta.<alias>.optional`](./package_json.md#dependenciesmetaoptional) to `true`.

`pnpm-lock.yaml` records the tool as `<name>@aqua:<registry name>@<version>`, such as `jq@aqua:jqlang/jq@1.8.2`, with the download URL and the checksum for every platform its release has a file for. An install from the lockfile makes no request to the registry, and asks GitHub's API only for a download that keeps failing.

* The checksum is the one GitHub reports for the file. When GitHub reports none, pnpm downloads each distinct file it needs to lock and computes its checksum. Use [`supportedArchitectures.resolve`](./settings/dependency-resolution.md#lockfile-coverage-and-local-downloads) to limit the platforms it locks.
* [`minimumReleaseAge`](./settings/dependency-resolution.md#minimumreleaseage) applies to the tool's release, and to the release of the registry that pnpm reads.

[`pnpm update --latest`](./cli/update.md#--latest--l) moves the selector to the newest stable release and keeps its range operator, such as `^1.8.2` to `^1.9.0`. A selector that names a prerelease newer than the stable release keeps it.

[`pnpm add -g`](./global-packages.md#tools-from-their-publishers) installs a tool globally.

Resolving a tool asks GitHub's API for the tool's releases. GitHub allows 60 such requests an hour from one address without a credential. pnpm sends the token in `GH_TOKEN`, or else `GITHUB_TOKEN`, when one is set.

When a download from `https://github.com/<owner>/<repository>/releases/download/` still answers with a server error, `408`, or `429` after the [retries](./settings/network.md#fetchretries), pnpm downloads the file through GitHub's API and checks it against the checksum in `pnpm-lock.yaml`. This takes two API requests for each file.

pnpm installs a tool that is released as a program on its own, as a gzip-compressed program (`.gz`), or as a `.tar.gz`, `.tar.xz`, `.tar.zst`, or `.zip` archive. A tool the registry builds from source, or one released in another format, fails with an error that names the reason. A `.tar.zst` archive may use a zstd window of up to 128 MiB, the most that `zstd --long=27` uses. The [WebAssembly distribution](./webcontainers.md) does not install `.tar.zst` archives.

A link in a tool's archive is installed as a copy of the file or directory it points to. pnpm leaves out a link that points outside the archive, points to nothing in it, or loops. An archive whose links reach more files than it has files and links fails to install.

## Tools from GitHub releases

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

## Tools built from crates

Added in: v12.29.0

A `crate:` entry of `devDependencies` builds the executables of a crate from its sources and links them into `node_modules/.bin`:

```json title="package.json"
{
  "devDependencies": {
    "cargo-nextest": "crate:cargo-nextest@0.9.100"
  }
}
```

The entry has the form `"<alias>": "crate:<name>@<requirement>"`. `<requirement>` is a Cargo version requirement. A complete version, such as `0.9.100`, selects that release alone, as `cargo install` does. Without a requirement, pnpm takes the newest stable release. pnpm skips releases younger than [`minimumReleaseAge`](./settings/dependency-resolution.md#minimumreleaseage). The crate is not added to `Cargo.toml`, and `cargo.enabled` does not need to be set.

[`pnpm add --save-tool`](./cli/add.md#--save-tool) writes the entry:

```sh
pnpm add --save-tool crate:cargo-nextest
```

pnpm builds the crate with the `Cargo.lock` it is published with, as `cargo install --locked` does. A crate published without a `Cargo.lock` fails the install.

* The build runs the build scripts and procedural macros of the crate and of everything it depends on. pnpm builds the crate only when [`allowBuilds`](./settings/build.md#allowbuilds) approves `crate:<name>` for every version, such as `crate:cargo-nextest`, or `<name>@crate:<version>` for one, such as `cargo-nextest@crate:0.9.100`, and refuses with `ignoreScripts`. An approval of an npm package of the same name does not approve the crate. [`dangerouslyAllowAllBuilds`](./settings/build.md#dangerouslyallowallbuilds) approves every crate that no rule denies. `ignoreScripts` also refuses a build that an earlier install left in the store.
* The crate can only be a development dependency, like an [`aqua:` tool](#tools-from-their-publishers).
* The build uses the stable Rust toolchain, which pnpm installs unless [`runtimeOnFail`](./settings/cli.md#runtimeonfail) leaves it to rustup.
* A `"rustup": "tool:*"` entry in `devDependencies` links the `rustup` command only. It does not put rustup's `cargo` and `rustc` proxies on `PATH`. A crate tool that picks a toolchain through them, such as `cargo-dylint`, runs the first `cargo` on `PATH`, such as the system rustup's proxy or the workspace's [Rust toolchain](./cargo.md#rust-toolchain). The `,rustup` group form, which provides the proxies, is only for [`pnpm add -g`](./global-packages.md#running-a-crate-with-rustup).

`pnpm-lock.yaml` records the crate as `<name>@crate:<version>`, such as `cargo-nextest@crate:0.9.100`, with the checksum of its archive. The archive holds the published `Cargo.lock`, which lists the checksum of every crate the build compiles, so the checksum in `pnpm-lock.yaml` pins them all. An install from the lockfile reads no index file and checks each archive against its checksum. It works with `--offline` once the store holds the build, or the archives and the Rust toolchain.

[`pnpm outdated`](./cli/outdated.md) lists newer releases of the crate, and [`pnpm update --latest`](./cli/update.md#--latest--l) moves its requirement to the newest stable release and keeps its operator. A complete version stays exact.

pnpm keeps each build in the store, so another project that installs the same release links it without building again. `pnpm install --force` builds it again, and [`frozenStore`](./settings/store.md#frozenstore) fails the install when the store does not hold the build.

## Tools from Python distributions

Added in: v12.31.0

A `pypi:` entry of `devDependencies` installs a Python distribution into an environment of its own and links its commands into `node_modules/.bin`:

```json title="package.json"
{
  "devDependencies": {
    "pre-commit": "pypi:pre-commit@>=4,<5"
  }
}
```

The entry has the form `"<alias>": "pypi:<name>@<specifiers>"`. `<specifiers>` are [PEP 440 version specifiers](https://packaging.python.org/en/latest/specifications/version-specifiers/). A bare version, such as `4.0.1`, selects that release alone. Without specifiers, pnpm takes the newest stable release. [`python.enabled`](./python.md#pythonenabled) does not need to be set, and the distribution is not added to `pyproject.toml`.

[`pnpm add --save-tool`](./cli/add.md#--save-tool) writes the entry:

```sh
pnpm add --save-tool pypi:pre-commit
pnx pypi:ruff --version
```

* pnpm links the commands of the distribution itself: its console and GUI entry points, and the scripts its wheel ships. The distributions it requires add no commands.
* Each tool is resolved on its own and gets its own environment. Two tools, or a tool and a [Python project](./python.md), can take different releases of one distribution.
* pnpm installs a tool from wheels only. Installing a wheel runs none of its code, so a tool needs no approval in [`allowBuilds`](./settings/build.md#allowbuilds). A tool that requires a distribution published without a wheel for the platform fails to resolve.
* The distribution can only be a development dependency, like an [`aqua:` tool](#tools-from-their-publishers).
* The distribution comes from the [Python index](./python.md#python-indexes) that claims its name. [`python.versions`](./python.md#pythonversions), [`python.overrides`](./python.md#pythonoverrides), and [`python.constraints`](./python.md#pythonconstraints) do not apply to a tool.
* [`minimumReleaseAge`](./settings/dependency-resolution.md#minimumreleaseage) does not apply to Python distributions.

`pnpm-lock.yaml` records the tool and each distribution of its environment as `<name>@pypi:<version>`, such as `pre-commit@pypi:4.0.1`. `<name>` is the distribution's [normalized name](https://packaging.python.org/en/latest/specifications/name-normalization/). Each entry pins the URL and the checksum of its wheels. The tool's entry records the Python version the environment is created with, and the tool's snapshot lists the other distributions. See [Python tools in the lockfile](./lockfile-format.md#python-tools).

* pnpm resolves the tool with the first Python interpreter it finds, or the one [`python.executable`](./python.md#pythonexecutable) names. An install from the lockfile uses an interpreter of the recorded version, and downloads one as it does for a [Python project](./python.md#pythonexecutable) when the machine has none.
* The lockfile covers the platform the tool was resolved on, or the platforms [`supportedArchitectures`](./settings/dependency-resolution.md#supportedarchitectures) names. An install takes the wheels and the distributions its platform needs. It fails on a platform that needs a wheel or a distribution the lockfile does not pin.
* When [`supportedArchitectures.resolve`](./settings/dependency-resolution.md#lockfile-coverage-and-local-downloads) changes, the next `pnpm install` locks the tool again for the new platforms, at the release the lockfile records. `pnpm update` also resolves it again.
* An install from the lockfile reads no index page. It works with `--offline` once the store holds the wheels and an interpreter.

`pnpm update` resolves the tool again within its specifiers. [`pnpm outdated`](./cli/outdated.md) and [`pnpm update --latest`](./cli/update.md#--latest--l) do not cover Python tools. `pnx pypi:<name>` runs a tool without adding it to a project. `pnpm add -g` does not install Python tools.

pnpm keeps each environment in the store, so another project that installs the same release links it without installing again. `pnpm install --force` installs it again, and [`frozenStore`](./settings/store.md#frozenstore) fails the install when the store does not hold the environment.

## Building a dependency with a project's own tools

The build scripts of a dependency run with the Node.js that the workspace root pins. If the root pins none, they run with the Node.js of your system. The projects that install the dependency share that one build, even when they pin different Node.js versions.

To build the dependency once per Node.js version, make `node` a peer dependency of it. Use [`packageExtensions`](./settings/dependency-resolution.md#packageextensions) when the package does not declare the peer itself:

```yaml title="pnpm-workspace.yaml"
packageExtensions:
  example-native:
    peerDependenciesMeta:
      node:
        optional: true
    peerDependencies:
      node: '*'
```

Each project pins its Node.js with [`devEngines.runtime`](./package_json.md#devenginesruntime) in its own `package.json`:

```json title="app-a/package.json"
{
  "dependencies": {
    "example-native": "^1.0.0"
  },
  "devEngines": {
    "runtime": {
      "name": "node",
      "version": "22.11.0",
      "onFail": "download"
    }
  }
}
```

After `pnpm install`:

* Each Node.js version gets its own copy of `example-native`. `pnpm-lock.yaml` lists the copies with the peer in parentheses, such as `example-native@1.0.0(node@runtime:22.11.0)`.
* The build scripts of a copy run with the Node.js of its peer.
* A project that pins no Node.js gets the copy built with the Node.js that the workspace root pins.

If the root pins no Node.js either, set [`projectScopedOptionalPeers`](./settings/peer-dependencies.md#projectscopedoptionalpeers) to `true`. Without it, a project on the Node.js of your system can get the copy built for another project's Node.js.

pnpm writes these settings for you in [one case](./settings/build.md#allowbuilds): when you approve the build of a package that ships a `binding.gyp`.

The same works for a tool other than Node.js. For example, a dependency whose build script runs `jq` can take `jq` as a peer. A project that lists `"jq": "aqua:jqlang/jq@^1.8.2"` in `devDependencies` then builds its copy with that `jq`.
