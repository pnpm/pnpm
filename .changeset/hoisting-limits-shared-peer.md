---
"pnpm": patch
---

`pnpm install` with `nodeLinker: hoisted` and `hoistingLimits` no longer installs a second copy of a peer dependency inside a package when the project already has the same copy next to it [#19328](https://github.com/pnpm/pnpm/issues/19328).
