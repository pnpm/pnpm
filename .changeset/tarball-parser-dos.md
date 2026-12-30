---
"@pnpm/store.cafs": patch
"pnpm": patch
---

Fixed `pnpm install` hanging on a crafted package tarball. pnpm now rejects tarballs with invalid entry sizes or PAX record lengths [pnpm/tasks#78](https://github.com/pnpm/tasks/issues/78) [pnpm/tasks#79](https://github.com/pnpm/tasks/issues/79).
