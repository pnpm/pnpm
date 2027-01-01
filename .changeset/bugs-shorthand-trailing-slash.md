---
"pnpm": patch
---

`pnpm bugs` now finds the issue tracker when the repository shorthand ends in a slash, as in `owner/repo/`. A repository written as a host and a path, such as `git.example.com/project`, now opens the issue tracker on that host. It previously opened a GitHub URL.
