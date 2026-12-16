---
"pnpm": patch
---

`pnpm version -r` now lists a change intent's summary under the highest bump the intent declares for a package, when the intent references that package both by name and by directory. Before, the changelog used whichever reference came first, so the summary could land under a lower heading or be dropped [#18956](https://github.com/pnpm/pnpm/issues/18956).
