---
"pnpm": patch
---

`pnpm patch-commit` now supports text-file and mode-only changes in WebContainers. Both package snapshots together can contain up to 64 MiB of file contents. A changed text file can contain up to 100,000 lines. A generated diff can contain up to 128 MiB. Binary content changes, symbolic links, and unsupported file names return an error [pnpm/tasks#63](https://github.com/pnpm/tasks/issues/63).
