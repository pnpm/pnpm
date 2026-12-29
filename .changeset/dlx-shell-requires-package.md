---
"pnpm": minor
---

`pnx --shell-mode` now requires `--package`. The command argument is run as a shell script, so it cannot also name the package to install. To run a shell command without installing a package, use `pnpm exec --shell-mode`.
