---
"pnpm": minor
---

A `crate:<name>@<requirement>` entry of `devDependencies` now builds the executables of a crate and links them into `node_modules/.bin`. `pnpm-lock.yaml` records the checksum of every crate the build compiles, so an install from the lockfile builds the same crates, also with `--offline`. The build runs only when `allowBuilds` approves the crate's name.
