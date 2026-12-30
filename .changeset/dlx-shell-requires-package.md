---
"pnpm": major
---

`pnx --shell-mode` now fails unless `--package` names the package to install. The command argument is always run as a shell script. Replace `pnx -c cowsay hi` with `pnx --package cowsay -c 'cowsay hi'`. To run a shell command without installing a package, use `pnpm exec --shell-mode`.
