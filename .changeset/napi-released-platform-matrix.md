---
"@pnpm/napi": patch
---

The `@pnpm/napi` loader only tries published platform package names for hosts in the release target matrix. Unsupported hosts now report that no addon is published for the platform instead of suggesting a missing `@pnpm/napi.<triple>` package, and little-endian POWER hosts no longer probe a `linux-ppc64-musl` package that is never published.
