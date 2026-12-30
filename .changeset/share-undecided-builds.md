---
"pnpm": patch
---

Packages whose build scripts are not approved yet are now hard linked from the store like other packages. pnpm previously copied or cloned their files on every install. A build that is approved later still runs on private copies of the files.
