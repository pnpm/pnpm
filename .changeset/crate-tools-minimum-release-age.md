---
"pnpm": patch
---

`pnx crate:<name>`, `pnpm add -g crate:<name>`, and `crate:` development dependencies now skip crate releases younger than `minimumReleaseAge`, as installs do for npm packages. pnpm reads the publish time from the Cargo index. To exempt a crate, list it in `minimumReleaseAgeExclude` as `crate:<name>`.
