---
"@pnpm/pnpr": minor
"@pnpm/pnpr-ui": minor
---

The `ghcr.io/pnpm/pnpr` container image now includes the web UI and serves it at `/-/ui/` without a `ui.dir` setting. Outside npm, pnpr installed as `<prefix>/bin/pnpr` serves the UI from `<prefix>/share/pnpr/ui` when that directory exists.
