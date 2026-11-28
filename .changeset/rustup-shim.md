---
"pnpm": minor
---

`pnpm shim add rust` and `pnpm add -g rust` now also add a `rustup` shim. On a machine without rustup, it answers `rustup which`, `rustup show active-toolchain`, `rustup run`, `rustup toolchain install`, `rustup component add`, and `rustup target add` from the toolchains in the pnpm store. The Rust tools then run with `RUSTUP_HOME` and `RUSTUP_TOOLCHAIN` set as rustup sets them, so tools that locate a toolchain through rustup, such as `cargo-dylint`, work without it. On a machine with rustup, the shim runs rustup.

A `rust-toolchain.toml` channel may now end in the host of the machine, such as `1.95.0-x86_64-unknown-linux-gnu`.
