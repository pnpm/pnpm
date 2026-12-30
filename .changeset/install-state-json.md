---
"pnpm": major
---

`pnpm install` rebuilds `node_modules` when upgrading from an older layout. The internal `lock.yaml` and `.modules.yaml` files use JSON, and workspace validation now reads `.pnpm-workspace-state-v2.json`.
