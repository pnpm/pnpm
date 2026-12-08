---
"pnpm": major
---

pnpm is no longer published as `@pnpm/exe`. Install the `pnpm` package. It is the same native executable and needs no Node.js. If you installed `@pnpm/exe` globally with npm, run `npm uninstall -g @pnpm/exe` before `npm install -g pnpm`.

A globally installed pnpm from v11.0.0 to v11.19.x fails to switch to a project that pins this version, because it looks for `@pnpm/exe`. Update it to v11.20.0 or newer.
