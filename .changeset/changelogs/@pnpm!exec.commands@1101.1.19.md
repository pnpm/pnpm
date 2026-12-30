## 1101.1.19

### Patch Changes

- `pnpm run` and `pnpm exec` no longer start an install when a scoped registry differs from the one the last install used, for example when the `.npmrc` that routes the scope is missing. The next `pnpm install` still resolves the affected packages against the current registry [#19211](https://github.com/pnpm/pnpm/issues/19211).

- Updated dependencies:
  - @pnpm/building.commands@1101.2.19
  - @pnpm/cli.utils@1101.0.38
  - @pnpm/config.reader@1102.4.1
  - @pnpm/deps.status@1100.1.39
  - @pnpm/engine.runtime.commands@1101.1.18
  - @pnpm/exec.esm-node-path-loader@1100.0.4
  - @pnpm/exec.lifecycle@1100.1.32
  - @pnpm/installing.client@1100.3.25
  - @pnpm/installing.commands@1101.4.15
  - @pnpm/workspace.injected-deps-syncer@1100.0.53
  - @pnpm/workspace.project-manifest-reader@1100.1.9
  - @pnpm/workspace.projects-filter@1100.0.58
  - @pnpm/workspace.projects-graph@1100.0.52
  - @pnpm/workspace.projects-reader@1101.1.10
