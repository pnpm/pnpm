---
"pnpm": major
---

pnpm now rejects unknown `--config.<key>` settings and undeclared `--no-*` flags. Use `--config.<key>=<value>` for settings without a flag.

Use a documented negative flag to turn off a boolean option. For example, use `pnpm publish --no-provenance`. On `install` and `add`, `--prod=false` and `--dev=false` still work.
