## 13.0.0-alpha.0

### Major Changes

- Removed the `peerDependencyRules`, `dedupePeers`, and `dedupePeerDependents` install options. An install reports every unmet peer dependency, and resolves peers as it does with `dedupePeers` and `dedupePeerDependents` off.

- `pack` now rejects with `ERR_PNPM_PACK_UNLISTED_DOTENV` when the tarball would include a `.env` or `.env.<name>` file that the `files` field of `package.json` does not list by its path. Before, it only logged a warning, and a glob such as `.env*` in `files` also silenced it. `.env.example`, `.env.sample`, and `.env.template` are still packed.

- Commands now reject with `ERR_PNPM_UNSCOPED_AUTH` when a `.npmrc` or `auth.ini` sets `_authToken`, `_auth`, `username`, `_password`, `tokenHelper`, `cert`, or `key` without a registry URL in the key. Before, the setting was sent to the registry declared in the same file, or to npmjs, with a deprecation warning.

- Removed the `projectScopedOptionalPeers` install option. A project now gets a missing optional peer only from its own dependencies, or from the workspace root's dependencies when `resolvePeersFromWorkspaceRoot` is on.
