---
"pnpm": patch
---

pnpm now treats `x`, `X`, `>=0.0.0`, and the other spellings that npm reads as `*` the same as `*`. A dependency or peer dependency with such a range resolves and checks the lockfile the way a `*` range does [#18942](https://github.com/pnpm/pnpm/issues/18942).
