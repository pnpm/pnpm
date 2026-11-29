---
"pnpm": patch
---

pnpm now installs the Rust toolchain of a `rust-toolchain.toml` whose `channel` ends in the host of the machine, such as `1.95.0-x86_64-unknown-linux-gnu`. Such a file was left to rustup.
