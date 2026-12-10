## 1100.0.42

### Patch Changes

- `pnpm install` no longer changes the directory that a `node_modules` symlink or junction points to when it replaces the link with a package. With `nodeLinker: hoisted`, pnpm moved the `node_modules` directory of the link's target into the installed package [#18637](https://github.com/pnpm/pnpm/issues/18637).
