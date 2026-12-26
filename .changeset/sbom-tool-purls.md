---
"pnpm": patch
---

`pnpm sbom` no longer describes tools and runtimes as npm packages. A tool whose downloads are all files of one GitHub release has a `pkg:github` purl. A `crate:` tool has a `pkg:cargo` purl. Any other tool, such as Node.js, has a `pkg:generic` purl. The SBOM also lists the download of every platform that `pnpm-lock.yaml` records for a tool [#19341](https://github.com/pnpm/pnpm/issues/19341).
