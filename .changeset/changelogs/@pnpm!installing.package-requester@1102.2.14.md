## 1102.2.14

### Patch Changes

- `pnpm add`, `pnpm remove` and `pnpm install` use less memory when they resolve the dependencies of a large workspace that has a lockfile. In a workspace with 1,800 projects, the heap peak of `pnpm add --lockfile-only` dropped from 4.2 GB to 1.9 GB.

- Updated dependencies:
  - @pnpm/exec.prepare-package@1100.0.51
  - @pnpm/resolving.local-resolver@1101.2.12
