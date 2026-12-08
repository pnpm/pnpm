---
"pnpm": patch
---

`aqua:` and `gh-release:` tools now install the files their archives ship as symbolic or hard links. For example, the WASI SDK's `clang`, a link to `clang-23`, is now installed.
