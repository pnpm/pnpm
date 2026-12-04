---
"pnpm": major
---

`pnpm deploy` now writes the `package.json` of the deployed project and of each workspace project it installs the way `pnpm pack` writes it. The `publishConfig` overrides, such as `main`, `exports`, and `bin`, are applied, and the `workspace:` and `catalog:` specifiers of the installed workspace projects become versions [#6693](https://github.com/pnpm/pnpm/issues/6693).
