---
"@pnpm/pnpr": patch
---

A `cache` grant that covers some packages of an upstream registry no longer lets the caller fetch the other packages from it. Cargo registries now report `auth-required` when anonymous callers have `cache` on only some packages [#19560](https://github.com/pnpm/pnpm/issues/19560).

A resolution that read a private upstream package on behalf of a caller with `read` but not `cache` is no longer shared with callers who cannot read that package.
