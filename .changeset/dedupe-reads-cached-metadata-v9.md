---
"pnpm": patch
---

`pnpm dedupe` reads registry metadata from the cache, as `pnpm install` does. It no longer requests the metadata of every locked version on each run. Against a registry that sends no `ETag` or `Last-Modified`, such as Azure Artifacts, each of those requests downloaded the full package metadata [#17758](https://github.com/pnpm/pnpm/issues/17758).

A `deprecated` notice in the lockfile can now be as old as the cached metadata. Run `pnpm audit deprecations` for current notices.
