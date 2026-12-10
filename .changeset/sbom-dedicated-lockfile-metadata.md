---
"pnpm": patch
---

`pnpm sbom` in a workspace with a lockfile per project now reads each project's dependencies from that project's own install. Before, a `file:` dependency such as `file:../lib` could be reported with the license and other metadata of another project's `lib`.
