---
"pnpm": patch
---

`pnpm install` on an Apple Silicon Mac without Rosetta now fails with `ERR_PNPM_ROSETTA_REQUIRED` when a command in `node_modules/.bin` is an Intel-only macOS program. pnpm locks such a program for an `aqua:` tool that publishes no Apple Silicon build. Running the command printed a stream of shell syntax errors.
