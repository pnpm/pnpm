---
"pnpm": patch
---

A git-hosted dependency that is built on install, such as one with a `prepare` script, now keeps its `bundleDependencies`. `pnpm pack` of a git repository now packs them too.
