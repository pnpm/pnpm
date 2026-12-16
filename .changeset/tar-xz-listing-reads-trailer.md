---
"pnpm": patch
---

Resolving a `gh-release:` or `aqua:` tool now fails if its `.tar.xz` release archive has a damaged end. pnpm no longer locks an archive that it cannot install [#19008](https://github.com/pnpm/pnpm/issues/19008).
