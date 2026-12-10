---
"pnpm": patch
---

`verifyDepsBeforeRun` now requires a workspace project to be installed when the selected project links it through an injected copy of another project, or through a bare path dependency such as `"b": "../b"`.
