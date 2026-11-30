---
"pnpm": patch
---

Fixed `pnpm self-update` and package manager version switching failing when an unused registry has an unsupported client certificate. Requests that follow redirects with a single HTTP client now reject a redirect that requires different TLS settings [#18583](https://github.com/pnpm/pnpm/issues/18583).
