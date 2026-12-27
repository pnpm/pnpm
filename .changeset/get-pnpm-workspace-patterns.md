---
"get-pnpm": patch
"pnpm": patch
---

`get-pnpm` now installs the pnpm version that the workspace root pins when a `packages` pattern that matches the project contains `.` or `..` segments or repeated slashes, such as `packages/./*`. It did not recognize such a project as part of the workspace.
