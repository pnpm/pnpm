---
"pnpm": patch
---

Outside a workspace, `pnpm install` no longer looks for a Python interpreter in the project's own directories on PATH, such as `node_modules/.bin`, or in relative PATH entries [#18998](https://github.com/pnpm/pnpm/issues/18998).
