---
"pnpm": patch
---

`pnpm pack -r`, `pnpm publish -r`, and `pnpm version -r` now check every workspace project's `engines`, `os`, `cpu`, and `libc` before running the projects' lifecycle scripts, the workspace root included. An incompatible `engines.pnpm` fails the command, an incompatible `engines.node` warns unless `engineStrict` is set, and an unsupported platform warns [pnpm/tasks#299](https://github.com/pnpm/tasks/issues/299).
