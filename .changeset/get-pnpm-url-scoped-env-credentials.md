---
"get-pnpm": patch
"pnpm": patch
---

The `pnpm` npm package now reads registry credentials from variables such as `NPM_CONFIG_//registry.example.com/:_authToken` when it downloads its native binary, as pnpm does.
