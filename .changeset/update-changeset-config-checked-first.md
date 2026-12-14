---
"pnpm": patch
---

`pnpm update --changeset` now reports an invalid `.changeset/config.json` or an unsafe `.changeset` directory before it updates any dependency. Previously the error came after the update, and the changeset for that update was lost.
