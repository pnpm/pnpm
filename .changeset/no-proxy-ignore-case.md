---
"pnpm": patch
---

`noproxy` and `NO_PROXY` entries now match hostnames regardless of letter case, so an entry such as `REGISTRY.EXAMPLE.COM` bypasses the proxy for `registry.example.com` [#19009](https://github.com/pnpm/pnpm/issues/19009).
