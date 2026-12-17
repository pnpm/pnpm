---
"pnpm": patch
---

The `v13` lockfile format now writes a project's `runtime:` specifier as `tool:`, as it writes the package keys. A `devEngines.runtime` entry was recorded as `"node": "runtime:24.6.0"` beside the key `node@tool:24.6.0`. pnpm reads either spelling.
