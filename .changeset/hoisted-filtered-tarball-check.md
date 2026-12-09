---
"pnpm": patch
---

A filtered `pnpm install --frozen-lockfile` with `nodeLinker: hoisted` now fails on a replaced local tarball that a previously installed, unselected project depends on, also under `--prod` or `--no-optional`.
