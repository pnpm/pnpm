---
"pnpm": minor
---

A direct dependency can now be marked optional with `dependenciesMeta.<name>.optional: true`, in any dependency group. pnpm skips such a dependency when it cannot be installed on the current platform, as it does an `optionalDependencies` entry. A project can now keep an `aqua:` or `gh-release:` tool in `devDependencies` and still install on a platform the tool has no download for.
