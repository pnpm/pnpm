---
"@pnpm/config": patch
"pnpm": patch
---

Fixed a leak of environment variables from project and workspace `.npmrc` files. JSON escapes and certain section headers could bypass the protections for registry URLs, proxy URLs, and credentials added for CVE-2026-55180.
