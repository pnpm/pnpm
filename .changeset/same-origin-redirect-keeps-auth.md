---
"pnpm": patch
---

Fixed tarball and metadata requests failing with a 401 from a registry that redirects to another path on the same host. pnpm now keeps the `Authorization` header on an HTTPS redirect that stays on the same origin [#18888](https://github.com/pnpm/pnpm/issues/18888).
