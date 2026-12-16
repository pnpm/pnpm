---
"pnpm": patch
---

pnpm now accepts versions and ranges whose numbers go up to JavaScript's `Number.MAX_SAFE_INTEGER` (`9007199254740991`), as npm does. Numbers above `900719925474099` were rejected [#18967](https://github.com/pnpm/pnpm/issues/18967).
