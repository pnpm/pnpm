---
"pnpm": patch
"@pnpm/pnpr": patch
---

A package that brings its own copy of a peer dependency now shares that copy with its dependencies when the copy in the project uses different peer dependencies. The dependencies could load a version that the package does not provide, or one that only another workspace project has.
