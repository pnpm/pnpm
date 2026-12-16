---
"pnpm": patch
---

Running `pnpm why` inside a workspace package now searches only that package and the workspace packages it depends on. It no longer reports dependencies that only a sibling package uses. Pass `--recursive` to search the whole workspace.
