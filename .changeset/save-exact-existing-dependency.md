---
"pnpm": patch
---

`pnpm add` now applies `--save-exact`, `--save-prefix`, and `--tilde` to a dependency that is already in `package.json`. For example, `pnpm add -E prettier` replaces `^3.10.3` with `3.10.3` [#19457](https://github.com/pnpm/pnpm/issues/19457).
