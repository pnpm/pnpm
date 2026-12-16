---
"get-pnpm": minor
---

Added `resolveRegistryConfig()`. It returns the registry, credentials and CA certificates for downloading pnpm, read only from the environment and user configuration. A project's `.npmrc` and `pnpm-workspace.yaml` cannot pick the registry or receive the credentials.
