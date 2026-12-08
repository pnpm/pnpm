---
"pnpm": major
---

pnpm is no longer published as `@pnpm/exe`. Install the `pnpm` package. It is the same native executable and needs no Node.js.

A globally installed pnpm older than v11.20.0 fails to switch to a project that pins this version, because it looks for `@pnpm/exe`. Update it to v11.20.0 or newer.
