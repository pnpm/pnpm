---
"@pnpm/config.reader": patch
"@pnpm/pkg-manifest.utils": patch
"@pnpm/workspace.projects-reader": patch
"pnpm": patch
---

Fixed `engineStrict` rejecting an install when a direct `node` runtime dependency meets `engines.node` and `engines.runtime` declares another version. Workspace projects without a runtime now use the root project's direct `node` runtime during the first install without a lockfile.
