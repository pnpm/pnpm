---
"@pnpm/fs.indexed-pkg-importer": patch
"pnpm": patch
---

When an install replaces a symlink or junction in `node_modules` with a package, pnpm now removes only the link and leaves the directory it points to untouched. With `nodeLinker: hoisted`, pnpm moved the `node_modules` directory of the link's target into the installed package [#18637](https://github.com/pnpm/pnpm/issues/18637).
