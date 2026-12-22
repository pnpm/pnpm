---
"pnpm": patch
---

`pnpm pack <tarball>` and tool installs from GitHub release archives now read every gzip member of a `.tgz`. A tar stream split across gzip members lost the files after the first member, or was rejected as unreadable [#19258](https://github.com/pnpm/pnpm/issues/19258).
