---
"pnpm": patch
---

Resolving a Bun runtime, such as `pnpm runtime set bun <version>` or a `bun@runtime:<version>` dependency, now retries the download of the release checksums. The checksums of each Bun release are cached in the pnpm cache directory, so a version resolved once resolves again without fetching them.
