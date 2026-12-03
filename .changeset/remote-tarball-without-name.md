---
"pnpm": patch
---

Installing a tarball URL or git-hosted dependency whose `package.json` has no `name` now fails with `ERR_PNPM_MISSING_PACKAGE_NAME`, as it does for a `file:` tarball. Such a package was installed under its dependency alias at version `0.0.0` when its `package.json` had none of the fields pnpm records, such as `{}` or `{"private": true}`.
