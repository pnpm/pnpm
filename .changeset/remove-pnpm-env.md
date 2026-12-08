---
"pnpm": major
---

Removed `pnpm env`. Use `pnpm runtime set node <version> -g` to install Node.js, `pnpm runtime unset node -g` to remove every installed version, and `pnpm view node versions` to list its versions. `pnpm env` now fails with `ERR_PNPM_ENV_REMOVED`.
