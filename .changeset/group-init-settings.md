---
"pnpm": minor
---

You can now group the settings for `pnpm init` under an `init` section in `pnpm-workspace.yaml`. The section accepts `type`, `packageManager`, `version`, `license`, and `author` with `name`, `email`, and `url`. The existing setting names still work. If a file sets both, the value in the `init` section is used.
