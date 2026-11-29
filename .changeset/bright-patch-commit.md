---
"pnpm": patch
---

`pnpm patch-commit` now records text-file and file mode changes when package snapshots and generated diffs are each at most 128 MiB in WebContainers. It reports an error for binary content changes, symbolic links, and unsupported file names [pnpm/tasks#63](https://github.com/pnpm/tasks/issues/63).
