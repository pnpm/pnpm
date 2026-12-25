# @pnpm/pnpr-ui

## 0.1.0-alpha.25

## 0.1.0-alpha.24

## 0.1.0-alpha.23

### Minor Changes

- The `ghcr.io/pnpm/pnpr` container image now includes the web UI and serves it at `/-/ui/` without a `ui.dir` setting. The new `--ui-dir` flag and `PNPR_UI_DIR` environment variable override `ui.dir`. The image sets `PNPR_UI_DIR`, so a container that served a mounted UI through `ui.dir` must set `PNPR_UI_DIR` to that directory instead.

### Patch Changes

- The web UI now serves its Inter font itself and no longer loads it from Google Fonts. Its Content Security Policy allows fonts from pnpr only.

## 0.1.0-alpha.22

## 0.1.0-alpha.21

## 0.1.0-alpha.20

## 0.1.0-alpha.19

## 0.1.0-alpha.18

## 0.1.0-alpha.17

## 0.1.0-alpha.16

## 0.1.0-alpha.15

### Minor Changes

- pnpr serves a web UI at `/-/ui/` when the new `@pnpm/pnpr-ui` package is installed next to it, for example with `pnpm add -g @pnpm/pnpr,@pnpm/pnpr-ui`. The new `ui` setting turns the UI off or serves it from another directory.
