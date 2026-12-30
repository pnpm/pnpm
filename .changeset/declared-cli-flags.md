---
"pnpm": major
---

Put command-specific options after the command, as in `pnpm add -D example`. Global options still work on either side.

pnpm now rejects unknown `--config.<key>` settings and undeclared `--no-*` flags. Use `--config.<key>=<value>` for settings without a flag.
