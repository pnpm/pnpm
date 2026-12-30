---
"@pnpm/config.reader": patch
"@pnpm/pkg-manifest.utils": patch
"@pnpm/workspace.projects-reader": patch
"pnpm": patch
---

Fixed `engineStrict` rejecting compatible projects when Node.js is pinned with an exact runtime dependency, such as `"node": "runtime:24.1.0"`. If the lockfile has no version for it yet, pnpm now checks the project against the pinned version. Workspace projects without their own runtime are checked against the version the root project pins.
