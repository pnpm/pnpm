---
"@pnpm/pnpr": patch
---

Hosted OCI manifest, tag list, and referrer requests no longer parse the whole repository document on every request. The registry parses a document once per change and reuses it until the repository changes. Hosted Cargo, PyPI, and Maven reads reuse parsed documents the same way [#19051](https://github.com/pnpm/pnpm/issues/19051).
