---
"@pnpm/pnpr": patch
---

A bare boolean flag such as `--disable-pipeline` or `--osv` can now come before a subcommand. `pnpr --disable-pipeline config check` failed because the flag read `config` as its value. With `pnpr serve`, an explicit `--disable-pipeline=false` or another `--disable-*=false` flag now overrides its environment variable.
