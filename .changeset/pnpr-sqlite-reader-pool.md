---
"@pnpm/pnpr": patch
---

pnpr reuses its SQLite read connections when many requests arrive at once. A burst of reads no longer opens and closes a connection for each read. Verifying an OIDC workload credential no longer rebuilds the verifier on every request [#19059](https://github.com/pnpm/pnpm/issues/19059).
