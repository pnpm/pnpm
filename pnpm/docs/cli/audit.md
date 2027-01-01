---
id: audit
title: pnpm audit
---

Checks for known security issues with the installed packages.

If security issues are found, try to update your dependencies via `pnpm update`.
If a simple update does not fix all the issues, use [overrides] to force
versions that are not vulnerable. For instance, if `lodash@<2.1.0` is vulnerable,
use this overrides to force `lodash@^2.1.0`:

```yaml title="pnpm-workspace.yaml"
overrides:
  "lodash@<2.1.0": "^2.1.0"
```

Or alternatively, run `pnpm audit --fix`.

If you want to tolerate some vulnerabilities as they don't affect your project, you may use the [`audit.ignore`] setting.

`pnpm audit` queries the registry's `/-/npm/v1/security/advisories/bulk` endpoint. The response does not include CVE identifiers, so advisories are identified by the GitHub advisory ID (GHSA) in their URL.

The command exits with code `1` when an advisory at or above the [audit level](#--audit-level-severity) remains after ignored advisories are removed. This also applies to `--ignore` and `--ignore-unfixable`, which save the IDs first.

[overrides]: ../settings/dependency-resolution.md#overrides
[`audit.ignore`]: #auditignore

## Commands

### signatures

```sh
pnpm audit signatures
```

Verifies the ECDSA registry signatures of installed registry packages against the public keys each registry publishes at `/-/npm/v1/keys`. pnpm respects scoped and prefix-routed registries configured via [`registries`](../settings/dependency-resolution.md#registries), and skips registries that do not publish signing keys as well as tarball, git, and directory dependencies.

Signatures are verified against the package integrity recorded in the lockfile. A package without recorded integrity cannot pass verification.

A registry signs the integrity of a package's `.tgz`. When the lockfile pins tars with [`lockfile.integrityTarget: tar`](../settings/store.md#lockfileintegritytarget), the signature is verified against the `.tgz` integrity the registry publishes, once pnpm has tied it to the tar hash in the lockfile. The store answers for a package whose tar hash it recorded, as it does for one installed with that setting. Any other package is downloaded and checked. A package that cannot be tied is reported as invalid, with the reason.

The command exits with code `1` if any package has an invalid signature, or if a registry advertises signing keys but a package was published without a signature. Combine with `--json` to get machine-readable output.

### deprecations

```sh
pnpm audit deprecations
```

Lists the installed packages that their registry marks as deprecated, with the message the publisher left. Each package shows the projects that depend on it directly, or a chain of packages that brings it in. When the package has a version that is not deprecated, the newest one is named.

pnpm reads registry metadata from its cache when that metadata is less than 5 minutes old, so right after an install no requests are needed. Older metadata is checked against the registry, so a package deprecated since then is reported. Tarball, git, and directory dependencies are skipped.

The command exits with code `1` if any installed package is deprecated. `--prod`, `--dev`, `--no-optional`, `--json`, `--ignore-registry-errors`, and workspace filters apply to it.

### engines

```sh
pnpm audit engines
```

Lists the installed packages that don't support the current Node.js version or platform, with what each one wants. Each package shows the projects that depend on it directly, or a chain of packages that brings it in. These are the packages an install warns about.

pnpm checks the packages against the Node.js version an install uses: the [`nodeVersion`](../settings/cli.md#nodeversion) setting, the Node.js version the lockfile pins for the root project, or the system Node.js. The platform includes [`supportedArchitectures`](../settings/dependency-resolution.md#supportedarchitectures). An optional dependency that an install skips is not listed. The command reads the lockfile and makes no registry requests.

The command exits with code `1` if any installed package is incompatible. `--prod`, `--dev`, `--no-optional`, `--json`, and workspace filters apply to it.

## Options

### --audit-level &lt;severity\>

* Type: **info**, **low**, **moderate**, **high**, **critical**
* Default: **low**

Only print advisories with severity greater than or equal to `<severity>`. Advisories below this level also do not fail the command.

An advisory whose severity is missing or not one of these values is reported with the severity `unknown`. It is printed and fails the command at every audit level.

This can also be set via [`audit.level`](#auditlevel) in `pnpm-workspace.yaml`.

### --fix

Add overrides to the `pnpm-workspace.yaml` file to force non-vulnerable versions of the dependencies.

If an existing override still allows a vulnerable version, `--fix` updates its value to a patched version. It lists overrides it cannot update this way, such as those with a wildcard package name.

Use `--fix=update` to fix vulnerabilities by updating the vulnerable packages in the lockfile instead of adding overrides.

If a package only accepts vulnerable versions of its dependency, `--fix=update` also updates that package when a newer version within its declared range no longer leads to a vulnerable version. The [`minimumReleaseAge`](../settings/dependency-resolution.md#minimumreleaseage) and [`trustPolicy`](../settings/dependency-resolution.md#trustpolicy) settings apply to the newer version as in any update. Packages listed in [`update.ignoreDeps`](../settings/dependency-resolution.md#updateignoredeps) are not updated for this reason.

When [`update.changeset`](../settings/dependency-resolution.md#updatechangeset) is `true`, `--fix=update` also writes a [change intent](../versioning.md) for the workspace packages whose dependencies it changed, with the same rules as [`pnpm update --changeset`](./update.md#--changeset).

When [`minimumReleaseAge`](../settings/dependency-resolution.md#minimumreleaseage) would block the minimum patched version, `--fix` adds it to [`minimumReleaseAgeExclude`](../settings/dependency-resolution.md#minimumreleaseageexclude) in `pnpm-workspace.yaml` so it can be installed.

### --no-add-release-age-exclusions

Skip automatic additions to `minimumReleaseAgeExclude` for both fix methods and interactive fixes. The release age policy can still block recently published patches unless an existing exclusion allows them. If the resolver selects a patch that the age policy blocks, `--fix=update` can exit with `ERR_PNPM_NO_MATURE_MATCHING_VERSION`. With `--fix=update`, the update still follows [`minimumReleaseAgeExcludePrune`](../settings/dependency-resolution.md#minimumreleaseageexcludeprune).

### --interactive, -i

Review the advisories selected by `--fix` and pick which ones to apply. Implies `--fix=override` when `--fix` is not given.

### --json

Output audit report in JSON format. With `--ignore` or `--ignore-unfixable`, the list of newly ignored IDs goes to stderr.

If the registry sends an advisory without an `id`, pnpm sets `id` to its GHSA ID, or to the package name and vulnerable range. When two advisories would get the same `id`, the later one gets a suffix such as `#2`.

`patched_versions` is `null` for an advisory with no published fix, so tooling can tell "no fix available" from "fix available at version X".

### --dev, -D

Only audit dev dependencies.

### --prod, --production, -P

Only audit `dependencies` and `optionalDependencies`.

### --optional

Audit `optionalDependencies`. This is the default.

### --no-optional

Don't audit `optionalDependencies`.

### --ignore-registry-errors

If the registry responds with a non-200 status code, the process should exit with 0.
So the process will fail only if the registry actually successfully responds with found vulnerabilities.

### --ignore-unfixable

Ignore all advisories with no resolution. An unfixable advisory without a GHSA ID cannot be ignored and fails the command with `ERR_PNPM_AUDIT_MISSING_GHSA`.

Their GHSA IDs are saved in `pnpm-workspace.yaml` the same way as with [`--ignore`](#--ignore-vulnerability). When both options are given, the IDs from both are saved.

### --ignore &lt;vulnerability\>

Ignore a vulnerability by its GitHub advisory ID (GHSA).

The ID is saved in `pnpm-workspace.yaml`, which is created if missing, and the report then lists the advisories that remain. It is added to [`audit.ignore`](#auditignore). If the file only has the deprecated `auditConfig.ignoreGhsas` list, the ID is added there.

## Configuration

`pnpm audit` is configured in the `audit` section of `pnpm-workspace.yaml`:

```yaml title="pnpm-workspace.yaml"
audit:
  level: high
  ignore:
    - GHSA-42xw-2xvc-qx8m
```

### audit.level

* Default: **low**
* Type: **info**, **low**, **moderate**, **high**, **critical**

Only print advisories with severity greater than or equal to this level. Same as the [`--audit-level`](#--audit-level-severity) flag.

### audit.ignore

A list of GHSA codes that will be ignored by the `pnpm audit` command.

```yaml title="pnpm-workspace.yaml"
audit:
  ignore:
    - GHSA-42xw-2xvc-qx8m
    - GHSA-4w2v-q235-vp99
    - GHSA-cph5-m8f7-6c5x
    - GHSA-vh95-rmgr-6w4m
```

Since v12.4.0, ignored advisories are left out of the vulnerability
total and the per-severity counts, and reported separately. When every advisory
found is ignored, the summary says so rather than reporting a clean audit.

### audit.unused

Choose what happens to [`audit.ignore`](#auditignore) entries that no longer appear in the registry report. pnpm checks the list before filtering out advisories resolved by patches.

* `ignore` (default) keeps the list unchanged.
* `warn` lists unused IDs on stderr during `pnpm audit` and `pnpm audit --fix`. It leaves the list unchanged.
* `prune` removes unused IDs when you run `pnpm audit --fix`.

pnpm skips both warnings and pruning when you select workspace projects or exclude dependency groups, for example with `--filter`, `--prod`, `--dev`, or `--no-optional`. An advisory missing from a partial report may still apply to other dependencies.

```yaml title="pnpm-workspace.yaml"
audit:
  unused: warn
  ignore:
    - GHSA-42xw-2xvc-qx8m
```

### audit.ignorePrune

Added in: v12.0.0

This setting is deprecated. Replace `true` with `unused: prune` and `false` with `unused: ignore` under `audit`. If you set both in the same file, `audit.unused` takes precedence.

:::info

`auditLevel` and `auditConfig.ignoreGhsas` are deprecated names for `audit.level` and `audit.ignore`, and pnpm still reads them. When both spellings are set, the `audit` section takes precedence and a warning is printed.

`auditConfig.ignoreCves` is not recognized. Replace each CVE with the matching `GHSA-xxxx-xxxx-xxxx` ID, shown in the `More info` column of `pnpm audit` output, under [`audit.ignore`](#auditignore).

:::
