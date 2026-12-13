---
"pnpm": patch
---

Fixed frozen installs using a stale workspace link in a snapshot after merging branch lockfiles. A package snapshot that pointed at the dependency's old publish directory now points at the reconciled one.
