---
"pnpm": patch
---

In a workspace with a shared lockfile, `pnpm add <pkg>@<version>`, `pnpm update --latest`, `pnpm update --workspace`, and `pnpm remove` now also update the dependencies of the edited project's injected copies in other projects. The copies used to keep the old dependencies, and the next `pnpm install --frozen-lockfile` failed with `ERR_PNPM_OUTDATED_LOCKFILE`.
