---
"get-pnpm": patch
"pnpm": patch
---

The pnpm installer now respects `.`, `..`, and repeated slashes in workspace package patterns when choosing between the workspace's pnpm version and a project's own version.
