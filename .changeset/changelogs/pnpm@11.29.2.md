## 11.29.2

This release carries security fixes. It limits trust in a Node.js release key that may have been stolen, and updates the `tar` and `minimatch` packages that ship with pnpm. It also trusts the newest Node.js release key, fixes `engineStrict` checks for projects that pin Node.js, and uses less memory in large workspaces.

### Patch Changes

- pnpm now rejects a Node.js release signed with a release key that the Node.js project revoked in December 2026, because the key may have been stolen. The releases that key signed earlier, such as Node.js 22.22.0, still install.

- Fixed known security vulnerabilities in the `tar` and `minimatch` packages that ship with `pnpm`. `tar` was updated to 8.2.3 and `minimatch` to 11.0.30.

- pnpm can now verify and install Node.js releases signed with the release key that the Node.js project added in December 2026. The embedded keys now match the current `nodejs/release-keys` list.

- Fixed `engineStrict` rejecting compatible projects when Node.js is pinned with an exact runtime dependency, such as `"node": "runtime:24.1.0"`. If the lockfile has no version for it yet, pnpm now checks the project against the pinned version. Workspace projects without their own runtime are checked against the version the root project pins.

- With the global virtual store, an entry point in a `"type": "module"` package now stays with the ESM loader that resolved it. `node --loader=ts-node/esm src/index.ts` runs again in a script [#18736](https://github.com/pnpm/pnpm/issues/18736).

- `pnpm run` and `pnpm exec` no longer start an install when a scoped registry differs from the one the last install used, for example when the `.npmrc` that routes the scope is missing. The next `pnpm install` still resolves the affected packages against the current registry [#19211](https://github.com/pnpm/pnpm/issues/19211).

- When installing a Git dependency, pnpm now checks the selected package for build scripts. A `binding.gyp` excluded from the package no longer triggers a build approval request [#19333](https://github.com/pnpm/pnpm/issues/19333).

- `pnpm add`, `pnpm remove` and `pnpm install` use less memory when they resolve the dependencies of a large workspace that has a lockfile. In a workspace with 1,800 projects, the heap peak of `pnpm add --lockfile-only` dropped from 4.2 GB to 1.9 GB.
