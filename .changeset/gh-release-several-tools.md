---
"pnpm": patch
---

A `gh-release:` dependency now picks the release assets whose names start with its alias. A repository that releases several tools side by side, such as `trailofbits/dylint` with `cargo-dylint` and `dylint-link`, can be installed once per tool under each tool's name.
