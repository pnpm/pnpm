---
"@pnpm/pnpr": patch
---

With the libSQL auth backend, a database constraint failure other than a duplicate, such as a `NOT NULL` or `CHECK` failure, is now reported as a database error. pnpr reported it as a taken username or email [#19017](https://github.com/pnpm/pnpm/issues/19017).
