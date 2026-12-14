---
"pnpm": minor
---

A runtime that a project depends on, such as `node@runtime:24`, is installed like a tool. pnpm links only its commands into `node_modules/.bin`, so the project no longer gets a `node_modules/node` directory. The hoisted linker still installs it at `node_modules/node` [#18923](https://github.com/pnpm/pnpm/pull/18923).
