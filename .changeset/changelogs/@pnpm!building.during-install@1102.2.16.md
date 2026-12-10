## 1102.2.16

### Patch Changes

- `pnpm install` now runs a package's build scripts only after the builds of its dependencies finish, including dependencies reached through shared dependencies and dependency cycles [pnpm/tasks#325](https://github.com/pnpm/tasks/issues/325).

- Updated dependencies:
  - @pnpm/pnpr.client@3.1.11
