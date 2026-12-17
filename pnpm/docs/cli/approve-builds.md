---
id: approve-builds
title: pnpm approve-builds
---

Approve or deny the build scripts of dependencies.

Since v12.30.0, this command is an alias of [`pnpm permissions approve --capability=build`](./permissions.md#pnpm-permissions-approve). It decides only the `build` capability and leaves agent skills awaiting approval.

The approved dependencies are added to [`permissions`] in `pnpm-workspace.yaml` with `build: true`, while unapproved ones are saved with `build: false`. You can also update these settings manually if you prefer.

Existing entries for other packages remain in [`allowBuilds`].

[`allowBuilds`]: ../settings/build.md#allowbuilds
[`permissions`]: ../settings/build.md#permissions

## Usage

You can run `pnpm approve-builds` without arguments to get an interactive prompt, or pass package names as positional arguments:

```sh
pnpm approve-builds esbuild fsevents !core-js
```

A bare name only approves default-registry dependencies. To approve a `file:`, git, or tarball dependency, use the full selector shown by `pnpm ignored-builds`. For example, run `pnpm approve-builds 'example@file:../example'`. A row marked `selector hidden` has no selector to copy, because it holds credentials or a query. Approve that dependency in the interactive prompt.

Running `pnpm approve-builds` without package arguments or `--all` when packages are awaiting approval requires an interactive terminal outside CI (`ERR_PNPM_APPROVE_BUILDS_NON_INTERACTIVE`).

Prefix a package name with `!` to deny it. Only mentioned packages are affected; the rest are left untouched. Approved packages that are awaiting approval are rebuilt right away. Naming a package both approved and denied fails with `ERR_PNPM_APPROVE_BUILDS_CONTRADICTING_ARGS`.

A named package that is not awaiting approval is decided anyway, so a policy can be written before the package is installed. pnpm warns about it and does not rebuild it.

During install, packages with ignored builds that are not yet listed in `permissions` or `allowBuilds` are automatically added to `permissions` in `pnpm-workspace.yaml` with the placeholder value `set this to true or false` under `build`, so you can manually set them to `true` or `false`.

In a workspace whose projects use different Node.js versions, an approved package that ships a `binding.gyp` also gets an optional `node` peer dependency, so each project builds it with its own Node.js. See [several Node.js versions](../settings/build.md#allowbuilds). Run `pnpm install` afterwards to build the separate copies.

Writing a build decision also removes the ignored legacy settings `onlyBuiltDependencies`, `onlyBuiltDependenciesFile`, `neverBuiltDependencies`, and `ignoredBuiltDependencies` from `pnpm-workspace.yaml`.

## Options

### --all

Approve all pending builds without interactive prompts. Cannot be combined with package names (`ERR_PNPM_APPROVE_BUILDS_ALL_WITH_ARGS`).

### --global, -g

Approve builds for [globally installed packages](../global-packages.md). See [`pnpm permissions approve --global`](./permissions.md#--global--g).
