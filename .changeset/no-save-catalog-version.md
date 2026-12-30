---
"pnpm": patch
---

`pnpm update --no-save <pkg>@<version>` now checks the requested version against the catalog range of a `catalog:` dependency, or against the range behind an `npm:` or `jsr:` alias. A version inside the range is locked without a misleading "Ignoring" warning. A version outside the range is skipped with a warning [#19489](https://github.com/pnpm/pnpm/issues/19489).
