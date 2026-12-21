---
"pnpm": patch
---

`pnpm install` once again creates the directories listed in `skills.dirs` in `pnpm-workspace.yaml` for approved skills. Your global `config.yaml` takes precedence. An empty list in either file turns agent skills off.

pnpm now preserves unrelated dangling symlinks when linking skills.
