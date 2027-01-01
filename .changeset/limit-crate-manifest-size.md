---
"@pnpm/pnpr": patch
---

`cargo publish` is now rejected if the crate's `Cargo.toml` is larger than 1 MiB. pnpr also limits how many published crates and Python distributions it checks at the same time, which bounds the memory that publishing can use [#19561](https://github.com/pnpm/pnpm/issues/19561).
