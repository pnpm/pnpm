---
"pnpm": patch
---

`trustPolicy: no-downgrade` now applies when pnpm resolves `jsr:` dependencies and dependencies from named registries such as `gh:`. Previously, pnpm could lock a version that the policy rejects, and a later `pnpm install --frozen-lockfile` on another machine failed [#19538](https://github.com/pnpm/pnpm/issues/19538).
