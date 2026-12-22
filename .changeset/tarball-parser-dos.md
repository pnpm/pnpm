---
"@pnpm/store.cafs": patch
"pnpm": patch
---

`pnpm install` no longer hangs or spins on CPU when given a crafted package tarball. A TAR header size at or above 2 GiB was rounded to 512-byte blocks with 32-bit bitwise operators, truncating to a zero stride so one record parsed forever. A PAX header record with a negative length moved the parser cursor backward, so two coordinated records cycled between two offsets forever. A PAX header could also declare a payload far larger than the archive, so the parser scanned gigabytes of absent data for one tiny archive. TAR entry sizes and PAX record lengths are now validated against the archive bounds [pnpm/tasks#78](https://github.com/pnpm/tasks/issues/78) [pnpm/tasks#79](https://github.com/pnpm/tasks/issues/79).
