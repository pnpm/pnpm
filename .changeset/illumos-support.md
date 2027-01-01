---
"pnpm": patch
---

pnpm can now be built from source on illumos. On illumos, `pnpm install` now installs optional dependencies whose `os` field is `sunos`, such as `@esbuild/sunos-x64`. `pnpm store prune` no longer fails there when a directory it tries to remove still has files in it.
