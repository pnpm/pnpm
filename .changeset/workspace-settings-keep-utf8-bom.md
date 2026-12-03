---
"pnpm": patch
---

`pnpm config set` now handles a `pnpm-workspace.yaml` that begins with a UTF-8 byte order mark. Setting the first key of such a file used to add a second entry with the same key. Adding a nested setting such as `allowBuilds.esbuild` used to fail with an invalid YAML error [#18645](https://github.com/pnpm/pnpm/issues/18645).
