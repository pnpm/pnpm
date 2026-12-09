---
"pnpm": minor
---

A `crate:<name>@<requirement>` entry of `devDependencies` now builds the executables of a crate and links them into `node_modules/.bin`. pnpm builds the crate with the `Cargo.lock` it is published with, and `pnpm-lock.yaml` records the checksum of the crate's archive, so an install from the lockfile builds the same crates, also with `--offline`. The build runs only when `allowBuilds` approves `crate:<name>` or `<name>@crate:<version>`, or when `dangerouslyAllowAllBuilds` is set.
