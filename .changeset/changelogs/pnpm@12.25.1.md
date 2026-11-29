## 12.25.1

### Patch Changes

- A crate installed globally with `rustup` can now run `cargo` and `rustc` outside a Rust project. pnpm sets `stable` as the default toolchain of the rustup it installs. `cargo dylint` failed with "Could not find git dependency root" before it had built its lint library. Add the crate again to fix an existing install.
