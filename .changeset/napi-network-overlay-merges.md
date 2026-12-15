---
"@pnpm/napi": patch
---

`proxyConfig` and `networkConfig` passed to the Node.js API now override only the fields they set. TLS and proxy settings from `.npmrc` and `pnpm-workspace.yaml`, such as `cafile`, `cert`, `strict-ssl`, and `https-proxy`, are kept for every field the options leave out [#18996](https://github.com/pnpm/pnpm/issues/18996).
