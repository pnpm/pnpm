---
"pnpm": patch
---

`pnpm list` and `pnpm why` now read `package.yaml` and `package.json5` manifests. Projects with these manifests were listed without a name and version, and `pnpm list --json` reported private ones as `"private": false`. The `--long`, `--find-by`, and `--ranges` options now read them in local directory dependencies too [#19334](https://github.com/pnpm/pnpm/issues/19334).
