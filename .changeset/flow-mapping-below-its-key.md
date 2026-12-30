---
"pnpm": patch
---

`pnpm add --save-catalog` and `pnpm add --allow-build` no longer corrupt `pnpm-workspace.yaml` after `pnpm config delete` has removed the last entry of `catalog` or `allowBuilds`. The delete leaves `{}` on the line below the key, and the next entry was written above it, so later commands failed with `Failed to parse pnpm-workspace.yaml`.
