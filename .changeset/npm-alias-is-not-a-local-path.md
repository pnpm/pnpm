---
"pnpm": patch
---

pnpm no longer reads a specifier that starts with `npm:` or another resolver's protocol as a local path. Such a specifier with `/` in it could resolve to a local directory. It now fails with `ERR_PNPM_SPEC_NOT_SUPPORTED_BY_ANY_RESOLVER` [#18959](https://github.com/pnpm/pnpm/issues/18959).
