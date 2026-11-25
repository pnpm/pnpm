---
"pnpm": patch
---

pnpm now keeps each Bun release's checksum list in the pnpm cache directory. Resolving a Bun version again, for example with `pnpm runtime set bun <version>` or a `bun@runtime:<version>` dependency, no longer downloads the list. pnpm also retries a failed download of the list.
