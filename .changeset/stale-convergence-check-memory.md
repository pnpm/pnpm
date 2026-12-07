---
"pnpm": patch
---

`pnpm install` no longer uses much more memory when convergence overrides such as `"pkg@": "1.0.0"` are set and many dependencies declare different ranges of the overridden package [#18742](https://github.com/pnpm/pnpm/issues/18742).
