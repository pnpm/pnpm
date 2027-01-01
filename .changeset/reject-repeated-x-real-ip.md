---
"@pnpm/pnpr": patch
---

When `trustedProxies.header` is `x-real-ip`, pnpr no longer trusts a request that carries more than one `X-Real-IP` header. Tokens restricted to a CIDR range are refused on such a request [#19563](https://github.com/pnpm/pnpm/issues/19563).
