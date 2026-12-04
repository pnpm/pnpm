---
"pnpm": patch
---

The WebContainer permission inheritance grant now re-verifies every directory it touches and reverts the change when a directory was replaced during the grant. A detected replacement fails the command without applying the grant [pnpm/tasks#63](https://github.com/pnpm/tasks/issues/63).
