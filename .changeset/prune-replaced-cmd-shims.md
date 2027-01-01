---
"pnpm": patch
---

pnpm now removes two kinds of leftover command files from `node_modules/.bin` when no installed package provides the command. They are the Windows `pnpm.cmd` files written over an older `pnpm.cmd`, and the commands created by the WebAssembly build of pnpm [#19557](https://github.com/pnpm/pnpm/issues/19557).
