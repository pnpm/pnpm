---
"pnpm": patch
---

Git dependencies written as `github://owner/repo`, `gitlab://group/subgroup/repo`, or `bitbucket://owner/repo` now resolve to the right repository. pnpm used to drop the owner or the top-level group [#19547](https://github.com/pnpm/pnpm/issues/19547).
