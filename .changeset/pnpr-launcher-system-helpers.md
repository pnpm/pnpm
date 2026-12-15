---
"@pnpm/pnpr": patch
---

The `pnpr` launcher that runs when the native binary was not installed no longer runs `readlink` or `dirname` from a `node_modules` or relative `PATH` entry. It also stops after 40 symlink hops [#19012](https://github.com/pnpm/pnpm/issues/19012).
