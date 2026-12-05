---
"pnpm": patch
---

`pnpm add <name>@<path>` and `pnpm update <name>@<path>` save the path with the `link:` protocol again, or `file:` for a tarball or an injected directory. A bare path could make the next `pnpm install` reject the lockfile pnpm had just written [#18700](https://github.com/pnpm/pnpm/issues/18700).
