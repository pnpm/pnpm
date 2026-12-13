---
"pnpm": patch
---

With `shellEmulator: true`, a glob that starts with a literal dot, such as `.env*` or `apps/*/.env*`, matches dotfiles again. Before, the script received the pattern unexpanded, and `.*` expanded to `..` and an empty argument [#18896](https://github.com/pnpm/pnpm/issues/18896).
