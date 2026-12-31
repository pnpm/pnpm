---
"pnpm": major
---

`pnpm install` rebuilds `node_modules` when its JSON manifest records an older layout. If `.modules.yaml` contains block YAML or cannot be read as JSON, move `node_modules` aside and run `pnpm install` again.

The internal `lock.yaml` and `.modules.yaml` files use JSON. Workspace validation now reads `.pnpm-workspace-state-v2.json`.
