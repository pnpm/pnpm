---
"pnpm": patch
---

Commands that remove a key from `package.json`, such as `pnpm remove` and `pnpm pkg delete`, now keep the other keys in their order. Previously the last key moved to the place of the removed one, which could change how Node.js resolves the conditions in `exports` [#19359](https://github.com/pnpm/pnpm/issues/19359).
