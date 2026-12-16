## 12.30.0

### Patch Changes

- `getDependents()` follows a project's own `optionalDependencies` only when `includeDependencies` is also set. It still follows the optional dependencies of packages when `includeOptionalDependencies` is set.

- `proxyConfig` and `networkConfig` passed to the Node.js API now override only the fields they set. The other TLS and proxy settings from `.npmrc` and `pnpm-workspace.yaml`, such as `cert`, `strict-ssl`, and `https-proxy`, are kept. A `networkConfig.ca` value replaces the certificates from both `ca` and `cafile` [#18996](https://github.com/pnpm/pnpm/issues/18996).
