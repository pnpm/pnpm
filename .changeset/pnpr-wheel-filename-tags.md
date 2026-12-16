---
"@pnpm/pnpr": patch
---

pnpr now rejects a Python wheel upload whose filename has an empty or malformed Python, ABI, or platform tag, or a build tag that does not start with a digit [#18980](https://github.com/pnpm/pnpm/issues/18980).
