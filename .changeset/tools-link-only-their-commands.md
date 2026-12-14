---
"pnpm": minor
---

`crate:`, `aqua:`, and `gh-release:` tools are installed like npm tools. pnpm links only their commands into `node_modules/.bin`, and places them in the global virtual store, so a project no longer gets a `node_modules/<name>` directory for a tool.
