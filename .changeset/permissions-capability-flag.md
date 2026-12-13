---
"pnpm": minor
---

`pnpm permissions approve` and `pnpm permissions list` accept `--capability=build` or `--capability=skills` to decide or list only that capability. With `--capability`, a package that has no pending request is approved or denied without a prompt, so it works in CI.

`pnpm permissions list` accepts `--status=granted`, `--status=denied`, or `--status=pending`, comma-separated, to list only those sections.

`pnpm approve-builds` is now an alias of `pnpm permissions approve --capability=build`, and `pnpm ignored-builds` is an alias of `pnpm permissions list --capability=build --status=denied,pending`. `pnpm ignored-builds` now prints its two groups as the "Denied" and "Awaiting approval" sections of `pnpm permissions list`.

`pnpm permissions approve` now rejects a bare package name that cannot identify a pending `file:`, `link:`, or tarball dependency, as `pnpm approve-builds` already did. A bare name can still deny a Git dependency.
