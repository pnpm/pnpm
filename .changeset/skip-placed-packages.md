---
"pnpm": patch
---

`pnpm install` no longer checks packages a second time when it already linked them into `node_modules/.pnpm` while resolving dependencies.
