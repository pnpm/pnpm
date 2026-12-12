---
"@pnpm/pnpr": patch
---

A `401` from a `cargo` registry that is not anonymously readable now carries `WWW-Authenticate: Cargo login_url="<base>/me"`, so `cargo` prints where to log in instead of a bare challenge.
