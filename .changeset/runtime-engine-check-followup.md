---
"@pnpm/config.reader": patch
"@pnpm/pkg-manifest.utils": patch
"@pnpm/workspace.projects-reader": patch
"pnpm": patch
---

Fixed `engineStrict` rejecting an install when a direct `node` runtime dependency meets `engines.node` and `engines.runtime` declares another version. Workspace projects without their own runtime are now checked against the root project's exact `node` runtime dependency when the lockfile has no version for it.
