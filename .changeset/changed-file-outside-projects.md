---
"pnpm": patch
---

A file changed outside every workspace project no longer counts as a changed project in the `[<since>]` selection. The pipeline report no longer listed the filesystem root `/` among changed projects for such a file [#19021](https://github.com/pnpm/pnpm/issues/19021).
