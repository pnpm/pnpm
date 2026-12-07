---
"pnpm": patch
"@pnpm/pnpr": patch
---

Crafted JSON, such as a malicious registry response, can no longer crash pnpm or pnpr with a stack overflow. `serde_json` is updated to 1.0.157, which fixes [RUSTSEC-2026-0649](https://rustsec.org/advisories/RUSTSEC-2026-0649) and [RUSTSEC-2026-0650](https://rustsec.org/advisories/RUSTSEC-2026-0650).
