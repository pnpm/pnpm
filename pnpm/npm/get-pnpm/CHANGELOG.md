# get-pnpm

## 0.2.1

### Patch Changes

- The pnpm installer no longer sends the credentials in a registry URL such as `http://user:pass@registry.example.com/` to a plain-HTTP registry on another machine. It still sends them over HTTPS and to a loopback address [#19253](https://github.com/pnpm/pnpm/issues/19253).

- `npx get-pnpm` now reads `${NAME-default}` and `${NAME:-default}` placeholders in npmrc files, and keeps a backslash-escaped placeholder literal, as pnpm does [#19261](https://github.com/pnpm/pnpm/issues/19261).

## 0.2.0

### Minor Changes

- Added `resolveRegistryConfig()`. It returns the registry, credentials and CA certificates for downloading pnpm. The registry is the one passed in, or else the one the environment and user configuration name. Credentials come from the user configuration and variables such as `NPM_CONFIG_//registry.example.com/:_authToken`. A project's `.npmrc` and `pnpm-workspace.yaml` cannot pick the registry or receive the credentials.

### Patch Changes

- If a setting is set as both `pnpm_config_<key>` and `PNPM_CONFIG_<KEY>`, pnpm now uses the variable that comes later in the environment, as npm does. The pnpm installer reads `npm_config_*` and `PNPM_CONFIG_*` variables the same way. An empty variable in one spelling no longer hides a value set in the other, except for settings where an empty value has a meaning [#19002](https://github.com/pnpm/pnpm/issues/19002).

- The pnpm installer now accepts a package if any of its npm registry signatures from a trusted, unexpired key verifies. Before, it checked only the first such signature, so a package signed during an npm key rotation could fail with "expired" or "is not valid" [#18941](https://github.com/pnpm/pnpm/issues/18941).

- When the pnpm package downloads its native binary on first run, the wrapper now reads the global `config.yaml` and `auth.ini` from `PNPM_CONFIG_HOME` when it is non-empty.

- The pnpm installer now reports "could not be found" for a requested version such as `toString` or `constructor`. Before, it treated these names as found and then crashed [#18985](https://github.com/pnpm/pnpm/issues/18985).

- pnpm can now download its executable from an Azure Artifacts feed that has not yet cached the executable's package from its upstream. The download no longer sends `sec-fetch-*` request headers, which made Azure Artifacts answer with a 400 [#18949](https://github.com/pnpm/pnpm/issues/18949).

- The installer now reads `HTTPS_PROXY`, `HTTP_PROXY`, `PROXY`, and `NO_PROXY` before their lowercase spellings, as `pnpm` does. An empty `https_proxy` no longer hides a proxy set in `HTTPS_PROXY` [#18984](https://github.com/pnpm/pnpm/issues/18984).

- The switch to the pnpm version pinned by `packageManager` and the pnpm installer now retry a registry response whose body was cut short or does not parse as JSON. Before, one truncated response failed the run with `ERR_PNPM_PNPM_ENGINE_IDENTITY_UNVERIFIABLE` or a JSON parse error [#18631](https://github.com/orgs/pnpm/discussions/18631).

## 0.1.1

### Patch Changes

- `get-pnpm` now stops with a clear error when asked to install a pnpm version below 12 on arm64 musl Linux, such as Alpine on ARM. npm has no working executable of those versions for that platform. The error suggests running `npx get-pnpm 12` [#10443](https://github.com/pnpm/pnpm/issues/10443).

- `npx get-pnpm` now warns when Command Prompt finds another `pnpm` in a quoted PATH directory ahead of the one it installed [#18643](https://github.com/pnpm/pnpm/issues/18643).

## 0.1.0

### Minor Changes

- pnpm now provides a prebuilt binary for Linux on LoongArch (loong64) with glibc.

### Patch Changes

- When the `pnpm` package downloads its native binary on first run, it now reads the registry and credentials from the global `auth.ini`, where `pnpm login` writes them, and from the `_auth` setting of the global `config.yaml`.

- `npx get-pnpm` now reads a `pnpm-workspace.yaml` or `package.yaml` that holds only blank lines or comments as empty. It failed with "expected a document, but the input is empty".

- `npx get-pnpm` now installs pnpm from a registry that carries no npm signatures, such as Azure Artifacts, by checking the download against the signatures on registry.npmjs.org. It failed with "carries no npm registry signature".

- When the `pnpm` package downloads its native binary on first run, a `${NPM_TOKEN?}` placeholder in `.npmrc` now expands to the variable. It expanded to an empty value, so the download was sent without credentials.

- When the `pnpm` package downloads its native binary on first run, credentials configured for a registry path, such as `//registry.example.com/org-a/npm/:_authToken`, are now sent only to that path. They were sent to any path on the same host.

## 0.0.13

### Patch Changes

- When the `pnpm` package downloads its native binary on first run, it now reads a global `config.yaml` that holds only blank lines or comments as no settings. Such a file made every command fail with "expected a document, but the input is empty" [#18172](https://github.com/pnpm/pnpm/issues/18172).

- When the `pnpm` package downloads its native binary on first run, it now works with registries that serve no per-version package documents, such as Azure Artifacts. If such a registry also removed npm's signatures, pnpm fetches them from registry.npmjs.org. The binary still comes from the configured registry and is checked against npm's signature.

## 0.0.12

### Patch Changes

- pnpm now provides a prebuilt binary for NetBSD 10 on x64 [#17803](https://github.com/pnpm/pnpm/issues/17803).

- `get-pnpm` now installs the version that a project in a hidden directory pins when the workspace's `packages` patterns exclude that project. It used to install the workspace root's pin for that project.

## 0.0.11

### Patch Changes

- `npx get-pnpm --no-modify-path`, or `PNPM_NO_MODIFY_PATH=1`, installs pnpm without adding it to PATH. Your shell config file and the Windows registry are left unchanged, and `pnpm setup` prints the lines to add yourself. It needs pnpm 12.16.0 or newer. An older version is refused before anything changes [#17349](https://github.com/pnpm/pnpm/pull/17349).

## 0.0.10

### Patch Changes

- `npx get-pnpm` no longer sends an auth token from npm config to a registry served over plain HTTP, unless the registry is on the local machine.

- When Corepack runs pnpm and the native binary has to be downloaded, the download now uses the proxy from pnpm's config. That proxy comes from `PNPM_CONFIG_HTTPS_PROXY` and the matching variables, the global `config.yaml`, and the user `.npmrc`. Previously, the download read the proxy only from `HTTPS_PROXY`, `HTTP_PROXY`, and `NO_PROXY` [pnpm/tasks#215](https://github.com/pnpm/tasks/issues/215).
