---
"pnpm": patch
---

`pnpm bugs` now finds the issue tracker when the repository shorthand ends in a slash, as in `owner/repo/`. If the repository starts with a host name that contains a dot, as in `git.example.com/project`, the command now opens the issue tracker on that host.
