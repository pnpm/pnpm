---
"pnpm": minor
---

When scripts fail, `pnpm run` with `--no-bail` or `bail: false` now exits with the highest exit code of the scripts that failed. It exited with code 1 for every failure. This applies to a run in a single project and to recursive and filtered runs [#19407](https://github.com/pnpm/pnpm/pull/19407).
