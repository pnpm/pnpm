---
"pnpm": patch
---

Fixed frozen installs using a stale workspace link after merging branch lockfiles. A project the merge added kept pointing at the dependency's old publish directory instead of the reconciled one.
