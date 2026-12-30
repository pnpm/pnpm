---
"pnpm": patch
---

`pnpm update --depth <n>` no longer updates an `npm:` dependency below the depth limit when the same dependency also occurs within the limit.
