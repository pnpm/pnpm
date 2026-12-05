---
"@pnpm/pnpr": patch
---

Fixed a shared build artifact blob upload occasionally failing with 502 Bad Gateway on Windows when several publishers uploaded the same blob at once to a registry that stores artifacts on the local filesystem.
