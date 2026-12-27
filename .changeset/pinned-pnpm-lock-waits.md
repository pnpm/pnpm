---
"pnpm": patch
---

In a project that pins another pnpm version, commands now start at once when that version is already installed. They used to wait silently, for up to 5 minutes, while another project looked up its pinned version, and until any running `pnpm store prune` finished [#19379](https://github.com/pnpm/pnpm/issues/19379).

pnpm now prints a warning when a command has to wait for `pnpm store prune` or for another process that looks up the same pnpm version.
