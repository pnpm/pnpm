## 11.29.1

This release carries security fixes. It updates vulnerable dependencies, makes pnpm read package tarballs the way npm does, and removes terminal control characters from `pnpm list --long` output. It also stops installs from changing the directory that a `node_modules` symlink or junction points to.

### Patch Changes

- Updated `cross-spawn`, `tar`, `glob`, and `minimatch` in `pnpm` to patched releases.

- pnpm now reads a directory entry in a package tarball as having no content, as npm does. A tarball whose directory entry declared a nonzero size could install different files with pnpm than with npm. A regular file entry whose path ends in `/` is now also read as a directory, as npm reads it.

- `pnpm list --long` and `pnpm why --long` now remove terminal control characters from the description, repository, and homepage of each package.

- When an install replaces a symlink or junction in `node_modules` with a package, pnpm now removes only the link and leaves the directory it points to untouched. With `nodeLinker: hoisted`, pnpm moved the `node_modules` directory of the link's target into the installed package [#18637](https://github.com/pnpm/pnpm/issues/18637).

- Build scripts now wait for dependency builds reached through shared dependencies and dependency cycles [pnpm/tasks#325](https://github.com/pnpm/tasks/issues/325).
