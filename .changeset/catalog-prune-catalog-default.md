---
"pnpm": patch
---

`catalog.unused: prune` no longer removes default catalog entries that a project or an override references as `catalog:default`, the long form of `catalog:`. It also keeps entries referenced with whitespace around the catalog name, such as `catalog: default`.
