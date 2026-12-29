---
"pnpm": patch
---

Commands such as `pnpm install` and `pnpm add` now name the file when the root `package.json` is not valid JSON. The error only gave the line and column.
