---
"pnpm": patch
---

`pnpm install --os`, `--cpu`, and `--libc` now install the runtime archive of the selected platform when the project uses the global virtual store. Before, pnpm kept the archive an earlier install had placed for another platform.
