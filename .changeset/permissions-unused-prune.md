---
"pnpm": minor
---

`permissions.unused` now accepts `prune`. With `permissions: {unused: prune, rules: {}}`, `pnpm install`, `pnpm add`, `pnpm update`, `pnpm remove`, and `pnpm dedupe` drop the `permissions` and `allowBuilds` entries from `pnpm-workspace.yaml` whose package is no longer in the freshly written lockfile.
