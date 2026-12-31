---
"pnpm": major
---

pnpm now fails with `ERR_PNPM_FILTER_LOG_REMOVED` when a pnpmfile defines `hooks.filterLog`. Remove the hook and use `loglevel` to control how much pnpm reports.
