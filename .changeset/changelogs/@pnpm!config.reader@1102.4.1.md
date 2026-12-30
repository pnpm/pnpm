## 1102.4.1

### Patch Changes

- Fixed `engineStrict` rejecting compatible projects when Node.js is pinned with an exact runtime dependency, such as `"node": "runtime:24.1.0"`. If the lockfile has no version for it yet, pnpm now checks the project against the pinned version. Workspace projects without their own runtime are checked against the version the root project pins.

- Updated dependencies:
  - @pnpm/exec.esm-node-path-loader@1100.0.4
  - @pnpm/pkg-manifest.utils@1100.4.15
  - @pnpm/workspace.project-manifest-reader@1100.1.9
