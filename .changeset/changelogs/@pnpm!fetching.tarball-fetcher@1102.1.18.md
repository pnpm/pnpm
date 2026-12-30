## 1102.1.18

### Patch Changes

- When installing a Git dependency, pnpm now checks the selected package for build scripts. A `binding.gyp` excluded from the package no longer triggers a build approval request [#19333](https://github.com/pnpm/pnpm/issues/19333).

- Updated dependencies:
  - @pnpm/exec.prepare-package@1100.0.51
  - @pnpm/fs.packlist@1100.0.16
