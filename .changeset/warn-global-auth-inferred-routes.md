---
"pnpm": patch
---

pnpm now prints a deprecation warning when a registry route inferred from `_auth` in the global `config.yaml` takes effect. The warning names the `registries` entry that preserves the route [pnpm/tasks#185](https://github.com/pnpm/tasks/issues/185).
