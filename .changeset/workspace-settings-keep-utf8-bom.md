---
"pnpm": patch
---

`pnpm config set` replaces the first setting in `pnpm-workspace.yaml` when the file begins with a UTF-8 byte order mark. The write preserves the mark.
