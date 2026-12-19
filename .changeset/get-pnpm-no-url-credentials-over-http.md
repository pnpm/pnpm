---
"get-pnpm": patch
"pnpm": patch
---

The pnpm installer no longer sends the credentials in a registry URL such as `http://user:pass@registry.example.com/` to a plain-HTTP registry on another machine. It still sends them over HTTPS and to a loopback address [#19253](https://github.com/pnpm/pnpm/issues/19253).
