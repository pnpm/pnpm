---
id: peer-dependencies
title: "Peer Dependency Settings"
sidebar_label: "Peer dependencies"
---

### autoInstallPeers

* Default: **true**
* Type: **Boolean**

When `true`, any missing non-optional peer dependencies are automatically installed. When `false`, a missing peer dependency stays missing and pnpm reports it.

Another workspace project's dependencies never supply a project's peer dependency. Only the project's own dependencies do, and the workspace root's dependencies when [`resolvePeersFromWorkspaceRoot`](#resolvepeersfromworkspaceroot) is `true`.

The version picked is the highest one satisfying the peer range. Since an automatically installed peer is not a dependency the project declares, [`resolutionMode`](./other.md#resolutionmode) treats it as a subdependency rather than a direct one, so `lowest-direct` does not lower it.

#### Optional peer dependencies

pnpm installs a missing optional peer dependency only if the project's own dependencies already install a version of it that satisfies the optional peer range. In that case, pnpm resolves the optional peer to that version. The workspace root's dependencies also count if [`resolvePeersFromWorkspaceRoot`](#resolvepeersfromworkspaceroot) is `true`.

A version that only another workspace project installs does not count. For example, if one project depends on `webpack` and another has `webpack-cli` in its `devDependencies`, only the second project gets a `webpack` instance that has `webpack-cli` as its optional peer.

pnpm skips that version if installing it would leave the project with an unmet peer dependency. This covers the version's own peers, the required peers that pnpm would install with it, and their peers in turn.

When selecting a workspace provider for a new project, pnpm prefers compatible optional peer versions already pinned in the lockfile.

A locked version can guide optional peer selection while another dependency still provides it. When you remove the last provider, `pnpm install` drops the binding even if the dependency that declares the optional peer stays on the same version. To clean up a binding left by an earlier install, run `pnpm dedupe` or `pnpm install --fix-lockfile`.

#### Version conflicts

If there are conflicting version requirements for a peer dependency from different packages, pnpm will not install any version of the conflicting peer dependency automatically. Instead, a warning is printed. For example, if one dependency requires `react@^16.0.0` and another requires `react@^17.0.0`, these requirements conflict, and no automatic installation will occur.

#### Conflict resolution

In case of a version conflict, you'll need to evaluate which version of the peer dependency to install yourself, or update the dependencies to align their peer dependency requirements. You can also set [`autoInstallPeersFromHighestMatch`](#autoinstallpeersfromhighestmatch) to `true`.

### autoInstallPeersFromHighestMatch

* Default: **false**
* Type: **Boolean**

When set to `true`, pnpm joins conflicting peer dependency ranges with `||` and installs the highest version that satisfies any of them. For example, if one dependency requires `react@^16.0.0` and another requires `react@^17.0.0`, pnpm installs the highest `react@17`.

Only semver ranges can be joined. Conflicting paths, aliases, or tags leave the peer dependency missing. Identical non-semver specifiers are preserved.

### addMissingPeerTypes

Added in: v12.12.0

* Default: **true**
* Type: **Boolean**

When `true`, every peer dependency of a dependency also makes the matching `@types` package an optional peer of it. A package with a peer dependency on `react` gets an optional peer dependency on `@types/react`, and one on `@babel/core` gets `@types/babel__core`. A package that already declares the `@types` package keeps its own declaration. pnpm does not install an `@types` package that nothing in your workspace depends on.

Many packages peer-depend on a library without declaring its `@types` package. TypeScript then looks for the types next to the package's own location. With [`virtualStoreType: global`](./node-modules.md#virtualstoretype) that location is outside your project, so the types your project installs are not found. With this setting, pnpm links the `@types` package next to every package that peer-depends on the library, as it does with any [optional peer dependency](#optional-peer-dependencies).

Changing this setting changes the lockfile.

### strictPeerDependencies

* Default: **false**
* Type: **Boolean**

If this is enabled, commands will fail if there is a missing or invalid peer
dependency in the tree.

The check runs when pnpm resolves dependencies. An install that fails it still
links `node_modules`, but it does not update `pnpm-lock.yaml`, so the next
install resolves and fails again.
An install from an up-to-date lockfile does not resolve, so it does not run
the check. Run `pnpm peers check` to check such a tree.

### resolvePeersFromWorkspaceRoot

* Default: **true**
* Type: **Boolean**

When enabled, dependencies of the root workspace project are used to resolve peer dependencies of any projects in the workspace.
It is a useful feature as you can install your peer dependencies only in the root of the workspace, and you can be sure that all projects in the workspace use the same versions of the peer dependencies.
