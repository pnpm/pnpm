---
"pnpm": minor
---

`pnpm login --cargo-registry <name>` now also writes the granted token to Cargo's credential file (`[registry]` for `crates-io`, `[registries.<name>]` otherwise), so the same token works for authenticated cargo commands such as `cargo publish --registry <name>` against registries that share pnpm's tokens, such as a pnpr `protocol: cargo` registry.
