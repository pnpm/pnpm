---
"pnpm": major
---

The `failIfNoMatch` setting is now on by default. A command fails with exit code 1 when its filters match no project. Pass `--no-fail-if-no-match` or set `failIfNoMatch: false` to turn off this error.

A recursive command without a filter that selects no project, such as `pnpm -r run build` in a workspace whose only project is the root, is not an error.
