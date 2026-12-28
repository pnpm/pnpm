---
"pnpm": patch
---

When a script fails, `pnpm -r run` and `pnpm --filter <selector> run` now exit with the exit code of that script, as `pnpm run` does in a single project. They exited with code 1 for every failed script. A run with `--no-bail` or `bail: false` still exits with code 1.
