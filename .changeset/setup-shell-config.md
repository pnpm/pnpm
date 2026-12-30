---
"pnpm": patch
---

`pnpm setup` now preserves symlinks and permissions when updating shell config files. It writes new files atomically and leaves a file created by another process intact.
