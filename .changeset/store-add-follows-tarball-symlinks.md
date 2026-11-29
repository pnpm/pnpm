---
"pnpm": patch
---

`pnpm store add <directory>` now adds a tarball that is a symlink to a file outside the directory, such as the links a Nix `linkFarm` creates. It used to skip such a tarball without a warning. A directory with no tarballs now fails with `ERR_PNPM_STORE_ADD_NO_TARBALLS`, which names the directory.
