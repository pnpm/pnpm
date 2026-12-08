---
id: web-ui
title: Web UI
---

Added in: v0.1.0-alpha.15

pnpr serves a web UI at `/-/ui/` for browsing its registries and packages. The
UI is the separate `@pnpm/pnpr-ui` package. Install it next to pnpr:

```sh
pnpm add -g @pnpm/pnpr@next,@pnpm/pnpr-ui@next
```

The comma puts both packages in one
[global install group](https://pnpm.io/global-packages#isolated-installations),
where pnpr can find the UI. With npm, run
`npm install -g @pnpm/pnpr@next @pnpm/pnpr-ui@next`.

Start pnpr and open `http://127.0.0.1:7677/-/ui/`. The UI talks to the server
that serves it, so it needs no [CORS](discovery.md) setting. To see private
packages, sign in with a password or with an [OIDC provider](oidc.md#browser-sign-in) that
offers browser sign-in. The UI keeps the session token in the tab's session
storage, so it survives a reload and ends when the tab closes.

pnpr serves the UI only when the
[registry surface](configuration.md#registry-resolver-and-artifact-surfaces) is
enabled. The UI makes no requests to other hosts, except for the images in
package READMEs.

## Settings

```yaml title="pnpr.yaml"
ui:
  enabled: true
  dir: ./pnpr-ui
```

- `enabled`: `false` serves no UI, even when `@pnpm/pnpr-ui` is installed.
  Defaults to `true`.
- `dir`: the directory of a built UI, such as the `dist` directory of
  `@pnpm/pnpr-ui`. A relative path is resolved against the directory of the
  config file. pnpr does not start when the directory has no `index.html`.
  Without `dir`, pnpr serves `@pnpm/pnpr-ui` when it is installed next to pnpr.
  The [`--ui-dir`](cli.md#options) flag and `PNPR_UI_DIR` override `dir`.

The `ghcr.io/pnpm/pnpr` [container image](installation.md#container-image)
includes the UI of the same release in `/usr/local/share/pnpr/ui` and sets
`PNPR_UI_DIR` to it. `PNPR_UI_DIR` overrides `dir`, so a container ignores
`dir` in its config. To serve another build from a container, set
`PNPR_UI_DIR` to its directory.
