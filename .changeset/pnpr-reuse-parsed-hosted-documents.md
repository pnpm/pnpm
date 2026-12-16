---
"@pnpm/pnpr": patch
---

Repeated hosted OCI manifest, tag list, and referrer requests are faster. The registry keeps recently read repository documents parsed in memory and reuses them while the repository is unchanged. Hosted Cargo, PyPI, and Maven reads use the same cache [#19051](https://github.com/pnpm/pnpm/issues/19051).
