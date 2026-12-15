---
"get-pnpm": patch
"pnpm": patch
---

The installer now reads `HTTPS_PROXY`, `HTTP_PROXY`, `PROXY`, and `NO_PROXY` before their lowercase spellings, as `pnpm` does. An empty `https_proxy` no longer hides a proxy set in `HTTPS_PROXY` [#18984](https://github.com/pnpm/pnpm/issues/18984).
