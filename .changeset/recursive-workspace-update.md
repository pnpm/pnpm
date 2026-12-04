---
"pnpm": major
---

`pnpm update` now updates dependencies across the workspace by default, even from a member directory. Use `pnpm --no-recursive update` to update only the current project.

`pnpm outdated` checks all workspace projects by default. Use `--no-recursive` to check only the current project.

`pnpm licenses list` reports licenses across the workspace when run at the root. Inside a member directory it reports that project's licenses.
