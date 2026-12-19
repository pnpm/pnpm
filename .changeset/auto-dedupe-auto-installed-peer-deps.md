---
"pnpm": patch
---

With `autoDedupe: true`, `pnpm install` now also deduplicates the dependencies of auto-installed peers, so `pnpm dedupe --check` passes right after an install [#19231](https://github.com/pnpm/pnpm/issues/19231).
