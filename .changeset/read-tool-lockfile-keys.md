---
"pnpm": patch
---

pnpm now reads lockfile entries that spell a tool's version with `tool:`, such as `node@tool:22.0.0`, the same as the `runtime:` spelling. pnpm still writes `runtime:`.
