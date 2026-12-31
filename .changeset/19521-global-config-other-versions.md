---
"@pnpm/config.reader": patch
"pnpm": patch
---

pnpm no longer warns when the global `config.yaml` holds settings that only a newer pnpm version reads, such as `globalPackagesConfig` [#19521](https://github.com/pnpm/pnpm/issues/19521).
