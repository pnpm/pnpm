---
"pnpm": patch
---

Updating or removing a setting in `pnpm-workspace.yaml` or the global `config.yaml` now keeps the comments and blank lines that follow it. For example, `pnpm approve-builds` no longer deletes the comment above the next `allowBuilds` entry [#19552](https://github.com/pnpm/pnpm/issues/19552).
