---
"pnpm": patch
---

On Windows, the `pnpm`, `pn`, `pnpx`, and `pnx` commands of a `pnpm` dependency now run through Node.js when its build script was blocked. Before, the `.cmd` shims failed with "is not recognized as an internal or external command" [#18747](https://github.com/pnpm/pnpm/issues/18747).
