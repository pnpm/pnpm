## 1101.0.20

### Patch Changes

- `pnpm add`, `pnpm remove` and `pnpm install` use less memory when they resolve the dependencies of a large workspace that has a lockfile. In a workspace with 1,800 projects, the heap peak of `pnpm add --lockfile-only` dropped from 4.2 GB to 1.9 GB.

- Updated dependencies:
  - @pnpm/engine.runtime.bun-resolver@1102.0.36
  - @pnpm/engine.runtime.deno-resolver@1102.0.36
  - @pnpm/engine.runtime.node-resolver@1101.3.16
  - @pnpm/resolving.local-resolver@1101.2.12
  - @pnpm/resolving.npm-resolver@1104.2.14
