---
"pnpm": patch
"get-pnpm": patch
---

The switch to the pnpm version pinned by `packageManager` and the pnpm installer now retry a registry response whose body was cut short or does not parse as JSON. Before, one truncated response failed the run with `ERR_PNPM_PNPM_ENGINE_IDENTITY_UNVERIFIABLE` or a JSON parse error [#18631](https://github.com/orgs/pnpm/discussions/18631).
