---
"pnpm": major
---

pnpm no longer bundles `node-gyp`. Packages that use it during installation should declare it in their dependencies. For a third-party addon, add the missing dependency with `packageExtensions`.
