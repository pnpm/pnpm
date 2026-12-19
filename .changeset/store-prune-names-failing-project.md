---
"pnpm": patch
---

When `pnpm store prune` cannot read what a registered project uses, such as a `pnpm-workspace.yaml` written for a newer pnpm, the error now names that project and suggests a fix [#19228](https://github.com/pnpm/pnpm/issues/19228).
