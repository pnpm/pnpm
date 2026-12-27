---
"pnpm": patch
---

In a project that pins an installed pnpm version, commands no longer wait while another project looks up its pinned version or while `pnpm store prune` cleans the project store. They used to wait silently, for up to 5 minutes in the first case [#19379](https://github.com/pnpm/pnpm/issues/19379).

pnpm now prints a warning when a command waits more than 5 seconds for `pnpm store prune`, or for another process that looks up the same pnpm version.
