---
"pnpm": patch
"@pnpm/pnpr": patch
---

Fixed a stack overflow in pnpm and pnpr that crafted JSON, such as a malicious registry response, could trigger by bypassing the JSON nesting limit. `serde_json` is updated to 1.0.157, which fixes [RUSTSEC-2026-0650](https://rustsec.org/advisories/RUSTSEC-2026-0650) and [RUSTSEC-2026-0649](https://rustsec.org/advisories/RUSTSEC-2026-0649).
