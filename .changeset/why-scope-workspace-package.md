---
"pnpm": patch
---

Running `pnpm why` inside a workspace package now searches only that package, as `pnpm list` does. It no longer reports dependencies that only a sibling package uses. Pass `--recursive` to search the whole workspace.
