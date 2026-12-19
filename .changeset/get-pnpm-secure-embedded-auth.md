---
"get-pnpm": patch
"pnpm": patch
---

The installer no longer sends credentials embedded in an `http://` registry URL when the registry is on another machine. HTTPS and loopback registries still receive them [#19253](https://github.com/pnpm/pnpm/issues/19253).
