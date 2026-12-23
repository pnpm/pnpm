---
"pnpm": patch
---

`pnpm install --frozen-lockfile --force` no longer fails on a missing or changed local tarball of an optional dependency for another platform, which it does not install. With `forceIgnoresPlatform`, pnpm installs that dependency and still checks its tarball.
