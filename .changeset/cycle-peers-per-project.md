---
"pnpm": patch
"@pnpm/pnpr": patch
---

Workspace projects that use different versions of a peer dependency now each load their own version inside a dependency cycle. One project could load the version of another project.
