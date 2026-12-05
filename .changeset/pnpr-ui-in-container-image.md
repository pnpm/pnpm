---
"@pnpm/pnpr": minor
"@pnpm/pnpr-ui": minor
---

The `ghcr.io/pnpm/pnpr` container image now includes the web UI and serves it at `/-/ui/` without a `ui.dir` setting. The new `--ui-dir` flag and `PNPR_UI_DIR` environment variable override `ui.dir`.
