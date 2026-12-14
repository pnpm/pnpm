---
"pnpm": patch
---

Runtimes, such as a `node@runtime:` dependency, are installed into the global virtual store again when a project uses its own virtual store. Projects that pin the same runtime share one copy, and pnpm removes the copy an earlier install left in `node_modules/.pnpm` [#18918](https://github.com/pnpm/pnpm/pull/18918).
