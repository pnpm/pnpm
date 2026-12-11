---
"pnpm": patch
---

Fixed `pnpm audit` reporting no patched version for advisories with a hyphen vulnerable range such as `1.0.0 - 2.0.0`. `pnpm audit --fix` now fixes those advisories. If an advisory lists several vulnerable ranges, the patched version is now above all of them.
