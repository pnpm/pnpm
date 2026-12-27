---
"pnpm": patch
---

`pnpm -r run` and `pnpm --filter <selector> run` now exit with the exit code of the script that failed, as `pnpm run` does in a single project. They exited with code 1 for every failed script. A run with `--no-bail` still exits with code 1.
