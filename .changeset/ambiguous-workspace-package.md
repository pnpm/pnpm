---
"pnpm": patch
---

`pnpm install` now fails when a dependency such as `workspace:*` matches two workspace projects that have the same name and version. The error names the directories of both projects. Previously pnpm linked one of them without a warning [#19281](https://github.com/pnpm/pnpm/issues/19281).
