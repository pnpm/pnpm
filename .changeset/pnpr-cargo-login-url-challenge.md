---
"@pnpm/pnpr": patch
---

A `401` from a `cargo` registry that is not anonymously readable now carries `WWW-Authenticate: Cargo login_url="<base>/me"`, the URL `cargo` prints when it asks the user to log in.
