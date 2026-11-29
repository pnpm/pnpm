---
"pnpm": minor
---

`pnpm add -g crate:<name>` builds the executables of a crate and links them into the global bin directory, such as `pnpm add -g crate:ripgrep@14`. `pnpm list -g` lists the crate as `crate:<name>`. `pnpm update -g` and `pnpm remove -g` take the same selector.
