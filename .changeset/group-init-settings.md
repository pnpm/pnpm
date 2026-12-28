---
"pnpm": minor
---

Added an `init` section to `pnpm-workspace.yaml` for the values `pnpm init` writes into a new `package.json`. The section groups `type`, `packageManager`, `version`, `license`, and `author.name`, `author.email`, and `author.url`, while the existing flat settings, environment variables, and command-line options keep working. Nested fields take precedence over their flat counterparts in the same file. Related to [pnpm/tasks#351](https://github.com/pnpm/tasks/issues/351).
