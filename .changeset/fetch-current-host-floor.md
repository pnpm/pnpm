---
"pnpm": patch
---

`pnpm install` with `supportedArchitectures.fetch` set to `current` or omitted now accepts a host that `supportedArchitectures.resolve` lists with a floor, such as `linux-x64-manylinux_2_28` on a Linux x64 glibc machine [#18711](https://github.com/pnpm/pnpm/issues/18711).
