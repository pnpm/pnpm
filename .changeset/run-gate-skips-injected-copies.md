---
"pnpm": patch
---

`verifyDepsBeforeRun` no longer requires a workspace dependency to be installed when the selected project holds an injected copy of it. It still requires the projects that copy links, and the projects linked through a bare path dependency such as `"b": "../b"`.
