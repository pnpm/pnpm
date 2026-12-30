---
"pnpm": patch
---

`pnpm install` and `syncInjectedDepsAfterScripts` no longer delete source files from a workspace package. This happened with `nodeLinker: hoisted` when a project depended on an injected workspace package both directly and through another injected package [#19471](https://github.com/pnpm/pnpm/pull/19471).
