---
"pnpm": minor
---

`gh-release:` and `aqua:` tools can now be read through a pnpr GitHub release mirror. Set `tools.github.mirror` in the global configuration. `pnpm-lock.yaml` keeps the github.com download URLs, so a lockfile works with and without the mirror.
