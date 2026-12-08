---
"@pnpm/pnpr": minor
---

The server no longer gives a project a peer dependency that another project in the request resolved. A request that sends `dedupePeerDependents` is refused with `ERR_PNPR_UNSUPPORTED_REQUEST_FIELD`.
