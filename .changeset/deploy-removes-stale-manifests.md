---
"pnpm": patch
---

`pnpm deploy` no longer leaves a stale `package.yaml` or `package.json5` next to the generated `package.json` in the deployed directory [#19403](https://github.com/pnpm/pnpm/issues/19403).

When `pnpm deploy` fails outside a workspace, the hint to run `pnpm run deploy` now also appears for projects using `package.yaml` or `package.json5`.
