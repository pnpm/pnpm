---
"@pnpm/pnpr": minor
"@pnpm/pnpr-ui": minor
---

The `ghcr.io/pnpm/pnpr` container image now includes the web UI and serves it at `/-/ui/` without a `ui.dir` setting. The new `--ui-dir` flag and `PNPR_UI_DIR` environment variable override `ui.dir`. The image sets `PNPR_UI_DIR`, so a container that served a mounted UI through `ui.dir` must set `PNPR_UI_DIR` to that directory instead.
