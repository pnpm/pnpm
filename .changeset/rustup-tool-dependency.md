---
"pnpm": minor
---

Added support for `rustup@tool:*` and `rustup@tool:<version>` in `devDependencies`. pnpm downloads rustup from the Rust distribution server, links it into `node_modules/.bin`, and sets `RUSTUP_HOME` to the shared `rustup/home` directory in the pnpm store when running scripts and `pnpm exec`, unless `RUSTUP_HOME` is already set.
