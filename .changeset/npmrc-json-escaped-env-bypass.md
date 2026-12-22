---
"@pnpm/config": patch
"pnpm": patch
---

A project `.npmrc` can no longer leak an environment variable through a JSON-escaped placeholder. pnpm dropped `${VAR}` placeholders in registry, proxy, and auth settings read from a repository-controlled `.npmrc`, but a value such as `_authToken="\u0024{NPM_TOKEN}"` hid the `$` as a JSON escape that pnpm decoded and expanded anyway. pnpm now drops such a setting whenever expanding it would substitute an environment variable, closing a bypass of the CVE-2026-55180 fix.
