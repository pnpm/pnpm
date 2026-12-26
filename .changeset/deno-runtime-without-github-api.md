---
"pnpm": patch
---

Installing a Deno runtime, for example with `pnpm runtime set deno latest -g`, no longer sends requests to GitHub's API. The installation could fail with `403 rate limit exceeded` on CI runners that share an IP address [#19326](https://github.com/pnpm/pnpm/issues/19326).
