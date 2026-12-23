---
"pnpm": patch
---

`pnpm install` and `pnpm add` no longer fail on package metadata that repeats a top-level key, such as the `modified` field that JFrog Artifactory sends twice. pnpm uses the last value [#19302](https://github.com/pnpm/pnpm/issues/19302).
