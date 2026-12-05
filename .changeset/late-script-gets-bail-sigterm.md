---
"pnpm": patch
---

When a recursive or parallel run bails, a script that started at the same moment now gets `SIGTERM` and the two-second grace, like the other running scripts. pnpm used to kill it at once with `SIGKILL`.
