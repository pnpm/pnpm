---
"pnpm": minor
---

`crate:`, `aqua:`, and `gh-release:` tools are installed like npm tools. pnpm links only their commands into `node_modules/.bin`, so a project no longer gets a `node_modules/<name>` directory for a tool. Unless `frozenStore` or `symlink: false` is set, pnpm places them in the global virtual store. The hoisted linker still installs them at `node_modules/<name>` [#18923](https://github.com/pnpm/pnpm/pull/18923).
