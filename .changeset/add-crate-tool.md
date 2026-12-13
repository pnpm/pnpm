---
"pnpm": minor
---

Added `pnpm add --save-tool`. It adds a `crate:`, `aqua:`, or `gh-release:` package to `devDependencies` as a tool, such as `pnpm add --save-tool crate:cargo-nextest`. A crate added this way does not need `cargo.enabled`.
