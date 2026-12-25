## 12.31.0

### Patch Changes

- `@pnpm/napi` now reports that no addon is published for hosts without a released platform package, such as `linux-loong64` and `netbsd-x64`. It previously told users to install an `@pnpm/napi.<triple>` package that does not exist. Little-endian POWER hosts no longer look for a `linux-ppc64-musl` package.
