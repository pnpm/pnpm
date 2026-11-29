---
"pnpm": minor
---

A crate installed globally can run with a rustup that pnpm installs for it. `pnpm add -g crate:cargo-dylint,rustup` downloads rustup into the store and runs the commands of the crate with it. That rustup keeps its toolchains in the store and leaves `~/.rustup` alone. `rustup@<version>` names a rustup version.
