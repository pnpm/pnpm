---
"pnpm": patch
---

When `pnpm -r exec` or `pnpm --filter <selector> exec` fails, the error now says why, for example that the command was not found. With `--no-bail` it also names every project that failed.
