---
"pnpm": patch
---

An `aqua:` tool whose Linux download is a glibc build, such as `aqua:sharkdp/hyperfine` on ARM64, is no longer installed on musl systems such as Alpine. The glibc build could not run there.
