---
"pnpm": major
---

The `failIfNoMatch` setting is now on by default. A command exits with code 1 when its `--filter` or `--filter-prod` selectors match no project. Pass `--no-fail-if-no-match` or set `failIfNoMatch: false` to let such a command exit with code 0.

A recursive command without a filter that selects no project, such as `pnpm -r run build` in a workspace whose only project is the root, still exits with code 0.
