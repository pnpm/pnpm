---
"pnpm": minor
---

`pnpm login --cargo-registry <name>` now also writes the granted token to Cargo's credential file. The token lands in `[registry]` for `crates-io` and in `[registries.<name>]` for any other registry. The same token then works for authenticated cargo commands such as `cargo publish --registry <name>` against registries that share pnpm's tokens, such as a pnpr `protocol: cargo` registry.
