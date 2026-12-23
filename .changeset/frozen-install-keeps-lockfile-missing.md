---
"pnpm": patch
---

`pnpm install --frozen-lockfile` no longer creates a missing `pnpm-lock.yaml` from the contents of `node_modules`. Previously the first run failed but wrote the file, so a second run passed [#19315](https://github.com/pnpm/pnpm/issues/19315).
