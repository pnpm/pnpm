## 12.30.1

### Patch Changes

- Git dependencies from repositories that use the SHA-256 object format now install. pnpm rejected their 64-character commit hashes as invalid [#19178](https://github.com/pnpm/pnpm/issues/19178).

- The experimental store loader now bundles `enhanced-resolve` 5.27.3, which resolves symlinks faster.

- The `v13` lockfile format now writes a project's `runtime:` specifier as `tool:`, as it writes the package keys. A `devEngines.runtime` entry was recorded as `"node": "runtime:24.6.0"` beside the key `node@tool:24.6.0`. pnpm reads either spelling.
