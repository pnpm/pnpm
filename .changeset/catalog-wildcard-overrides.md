---
"pnpm": minor
---

An override with a wildcard target, such as `"parent>@scope/*"`, can now use a `catalog:` value. Each matching dependency gets the version from its own catalog entry [#18572](https://github.com/orgs/pnpm/discussions/18572).
