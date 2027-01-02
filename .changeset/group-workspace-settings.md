---
"pnpm": minor
---

You can now group workspace settings under `workspace`. The flat setting names still work.

- `localResolution` decides when a plain version range resolves to a workspace package. It accepts `explicit`, `prefer`, and `if-newest`.
- `cycles` accepts `warn`, `ignore`, and `error`.
- `addToRoot` decides what `pnpm add` does in the workspace root without `-w`. It accepts `error`, `warn`, and `allow`.
- `symlinkLocalDeps` decides whether workspace dependencies are symlinked or copied. It accepts `always`, `when-possible`, and `never`. When it is set, pnpm ignores `injected` in `dependenciesMeta`.
- `syncLocalDepsAfterScripts` lists the scripts after which pnpm updates the copies.
