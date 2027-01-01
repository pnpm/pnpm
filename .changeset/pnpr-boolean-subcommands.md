---
"@pnpm/pnpr": patch
---

Boolean flags no longer consume a following subcommand as their value. Explicit disable flags now override their environment variables when using `pnpr serve`.
