---
"pnpm": patch
---

`supportedArchitectures` now reads a little-endian POWER Linux machine as `linux-ppc64le`. pnpm read it as `linux-ppc64be`, for example when a platform list names `current`.
