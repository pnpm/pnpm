---
"get-pnpm": minor
---

Added `resolveRegistryConfig()`. It returns the registry, credentials and CA certificates for downloading pnpm. The registry is the one passed in, or else the one the environment and user configuration name. Credentials come from the user configuration and variables such as `NPM_CONFIG_//registry.example.com/:_authToken`. A project's `.npmrc` and `pnpm-workspace.yaml` cannot pick the registry or receive the credentials.
