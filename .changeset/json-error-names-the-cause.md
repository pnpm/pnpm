---
"pnpm": patch
---

When a command run with `--json` fails, `error.message` now names the file that is broken and the reason. Commands such as `pnpm list --json` and `pnpm audit --json` printed only the step that failed, such as "finding workspace projects" [#19306](https://github.com/pnpm/pnpm/issues/19306).

`pnpm list` and `pnpm why` now report the `ERR_PNPM_BROKEN_LOCKFILE` error code when `pnpm-lock.yaml` cannot be parsed.
