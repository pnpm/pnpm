---
"pnpm": patch
---

pnpm now checks the signature on a Bun release's checksum list against the Bun release key before it installs a Bun runtime. A `tools.bun.mirror` must serve each release's `SHASUMS256.txt.asc`. pnpm keeps the signed list in the pnpm cache directory. Resolving a Bun version again, for example with `pnpm runtime set bun <version>` or a `bun@runtime:<version>` dependency, no longer downloads the list. pnpm also retries a failed download of the list.
