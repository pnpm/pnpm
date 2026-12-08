---
"pnpm": patch
---

`pnpm install` no longer rejects the lockfile it wrote when a custom resolver in the pnpmfile resolves a dependency to a `link:` or local directory. pnpm accepts such an entry if the resolver still returns the same directory [#18758](https://github.com/pnpm/pnpm/issues/18758).
