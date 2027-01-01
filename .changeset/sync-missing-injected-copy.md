---
"pnpm": patch
---

Scripts listed in `syncInjectedDepsAfterScripts` no longer fail with `ERR_PNPM_INJECTED_DEPS_SYNC_READ_DIR` when the directory of an injected dependency is missing. pnpm now creates the directory again and fills it from the workspace package [#19555](https://github.com/pnpm/pnpm/issues/19555).
