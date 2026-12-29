---
"pnpm": patch
---

With `trustLockfile: true` or `minimumReleaseAge: 0`, `pnpm add`, `pnpm remove`, and `pnpm install` after a `package.json` change no longer download registry metadata for locked packages that are already in the store. In a project with 1,135 locked packages and an empty metadata cache, `pnpm add` went from 216 requests to 2.
