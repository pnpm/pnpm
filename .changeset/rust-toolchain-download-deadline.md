---
"pnpm": patch
---

A Rust toolchain install now stops if downloading the toolchain takes longer than 15 minutes. For a channel that moves, such as `stable`, pnpm then uses the newest release of the channel already in the store [pnpm/tasks#286](https://github.com/pnpm/tasks/issues/286).
