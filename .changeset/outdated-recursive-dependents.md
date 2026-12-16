---
"pnpm": minor
---

`pnpm outdated -r` lists the projects that use a package only if they declare it with different specifiers, have it at different versions, or some of them are already up to date. A package that every project declares the same way, such as through a catalog, no longer fills the `Dependents` column with every project name. The table and list no longer split a package's row by dependency type [#18900](https://github.com/orgs/pnpm/discussions/18900).
