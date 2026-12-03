---
"pnpm": major
---

Tokens under `_auth` in the global `config.yaml` no longer decide where packages resolve from. A `"@"` token no longer makes its registry the default, and an `"@org"` token no longer routes `@org/*` packages. Declare those routes under `registries` in the same file. The `pnpm_config__auth` environment variable still routes packages as before [pnpm/tasks#185](https://github.com/pnpm/tasks/issues/185).

`pnpm login --scope` now keeps the scope's tokens for other registries in `_auth`.

The `registry` and `registries` settings in the global `config.yaml` now also choose where `pnpm self-update` and the download of a project's pinned pnpm version resolve from.
