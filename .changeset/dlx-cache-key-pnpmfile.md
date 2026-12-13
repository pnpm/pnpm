---
"pnpm": patch
---

`pnpm dlx` now reuses a cached install only when the pnpmfiles the install runs are unchanged. Before, editing a global or configured pnpmfile kept serving the install cached before the edit.
