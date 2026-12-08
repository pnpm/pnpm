---
"@pnpm/pnpr": patch
---

Fixed `pnpr verify` crashing on a stored version whose `integrity` is empty. It now reports that version's tarball as corrupted.
