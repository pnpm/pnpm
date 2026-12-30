---
"pnpm": patch
---

On Windows, a failed `pnpm add -g`, `pnpm update -g`, or `pnpm remove -g` no longer stops pnpm from updating the `.exe` of a global package afterwards.
