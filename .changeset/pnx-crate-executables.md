---
"pnpm": minor
---

`pnx crate:<name>` runs an executable of a crate, such as `pnx crate:ripgrep@14 --version`. pnpm downloads the crate and its dependencies into the store and builds them offline with a Rust toolchain from the store. `--package=crate:<name>` names the crate when the command is one of its other executables. A Package URL such as `pkg:cargo/ripgrep@14.1.1` names a crate too.
