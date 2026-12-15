---
"pnpm": patch
---

With `lockfile.format` set to `v13`, `pnpm-lock.yaml` records tools such as Node.js with `tool:`, as in `node@tool:22.0.0`. The `v9` format still records them with `runtime:` [#19025](https://github.com/pnpm/pnpm/issues/19025).
