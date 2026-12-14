---
"pnpm": minor
---

`pnpm outdated -r` lists the projects that use a package only if they declare it with different specifiers or have it at different versions. A package that every project declares the same way, such as through a catalog, no longer fills the `Dependents` column with every project name. The table and list show a package once per version, whatever dependency type each project declares it as [#18900](https://github.com/orgs/pnpm/discussions/18900).
