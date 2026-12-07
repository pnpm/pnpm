---
"pnpm": patch
---

pnpm no longer crashes on a version range that puts a wildcard after an operator, such as `=*` or `~*`. It reads these ranges as any version, as npm does. `^*` now matches any version as well, and `>*` matches none.
