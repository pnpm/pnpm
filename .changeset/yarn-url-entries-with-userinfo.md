---
"pnpm": patch
---

`pnpm import` no longer records a version pin for a `yarn.lock` entry whose key is a URL with an `@` in it, such as `git+ssh://git@github.com/org/repo.git` [#18953](https://github.com/pnpm/pnpm/issues/18953).
