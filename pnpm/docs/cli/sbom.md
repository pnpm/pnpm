---
id: sbom
title: pnpm sbom
---

Generate a Software Bill of Materials (SBOM) for the project.

A lockfile is required, but a package manifest is optional. Without a manifest,
the root component uses `unknown` as its name and `0.0.0` as its version, with no
license. The command does not create a package manifest.

Supported formats:

- **CycloneDX 1.7** (JSON)
- **SPDX 2.3** (JSON)

A license that is not an SPDX identifier or expression, such as `UNLICENSED`,
appears as a license name in CycloneDX. In SPDX it appears as a `LicenseRef-`
identifier that the document's `hasExtractedLicensingInfos` maps back to the
original text. Each `LicenseRef-` that a license expression names is listed there
too. If several packages name the same `LicenseRef-`, each package gets its own,
since their terms may differ.
`NONE` and `NOASSERTION` stay as they are.

## Usage

```sh
pnpm sbom --sbom-format cyclonedx
pnpm sbom --sbom-format spdx
pnpm sbom --sbom-format cyclonedx --lockfile-only
pnpm sbom --sbom-format spdx --prod
pnpm sbom --sbom-format cyclonedx --out sbom.cdx.json
pnpm sbom --sbom-format cyclonedx --split
pnpm sbom --sbom-format cyclonedx --exclude-peers
pnpm sbom --sbom-format cyclonedx --gather-license-texts
```

Inside a workspace, `pnpm sbom` supports filtering. When a single workspace package is selected, the root component in the SBOM uses that package's metadata.

Dependencies of explicitly selected projects belong to the report root. Dependencies
of workspace projects reached only through links belong to those projects' components.
If a workspace dependency cycle leads back to the root package, the report lists
that package once and links the dependency back to it.

A component resolved from a [named registry](../settings/dependency-resolution.md#namedregistries) carries the purl `repository_url` qualifier (for example `pkg:npm/foo@1.0.0?repository_url=https%3A%2F%2Fnpm.work.example.com%2F`), so the same name and version served by two registries does not collapse onto one component. Credentials that a `namedRegistries` URL may embed (userinfo or a query string) are stripped from the qualifier, while the origin and path are kept, since two registries can differ only by path.

A [tool](../tools.md) that does not come from npm has another purl:

| Tool | purl |
|---|---|
| downloaded from the files of one GitHub release | `pkg:github/<owner>/<repository>@<tag>` |
| built from a crate | `pkg:cargo/<name>@<version>` |
| downloaded from elsewhere, such as Node.js | `pkg:generic/<name>@<version>` |

If `pnpm-lock.yaml` records a download for each of several platforms, the SBOM lists them all. CycloneDX has a `distribution` external reference for each one, with the platforms in its `comment`. SPDX lists them in `sourceInfo`, and `downloadLocation` is `NOASSERTION`. Credentials, query strings, and fragments are stripped from the download URLs of tools.

Each CycloneDX report starts from its selected projects. It marks components reachable only through `devDependencies` with `scope: "excluded"` and the `cdx:npm:package:development` property. Runtime components, including installed optional dependencies, use the default required scope.

## Options

### --sbom-format &lt;cyclonedx|spdx\>

The SBOM output format. This option is required. Supported values: `cyclonedx`, `spdx`.

### --sbom-type &lt;library|application\>

* Default: **library**

The component type for the root package.

### --sbom-spec-version &lt;version\>

* Default: **1.7**
* Type: **1.5**, **1.6**, **1.7**

The CycloneDX specification version to emit. Only valid with `--sbom-format cyclonedx`.

### --gather-license-texts

* Only valid with `--sbom-format cyclonedx`

Attach the license texts found in each installed package and linked workspace project as CycloneDX license evidence on the dependency's component. The declared license stays unchanged. License files are matched by name (`LICENSE*`, `LICENCE*`, and `COPYING*`, case-insensitive) at the top level of the package directory. Every matching file is attached in full, except:

* files with a common source code or data extension, such as `.js` or `.json`
* symlinks
* blank files and files that are not UTF-8 text
* files over 1 MiB

A package without a license file produces no evidence, and neither does a run with `--lockfile-only`. One SBOM includes at most 64 MiB of license texts.

### --lockfile-only

Only use lockfile data (skip reading from the store).

### --sbom-authors &lt;names\>

Comma-separated list of SBOM authors. Written to `metadata.authors` in the CycloneDX output.

### --sbom-supplier &lt;name\>

SBOM supplier name. Written to `metadata.supplier` in the CycloneDX output.

### --out &lt;path\>

Write the SBOM to a file instead of stdout.

Use `%s` in the path as a placeholder for the package name and `%v` as a placeholder for the package version. In a workspace, a path containing `%s` writes one SBOM per selected package:

```sh
pnpm sbom --sbom-format cyclonedx --out out/%s.cdx.json
pnpm sbom --sbom-format cyclonedx --out out/%s-%v.cdx.json
```

### --split

Generate a separate SBOM for each selected workspace package. Without `--out`, the SBOMs are printed to stdout as NDJSON, one JSON document per line.

When `--split` is combined with `--out`, the output path must contain `%s`.

### --exclude-peers

Exclude peer dependencies from the SBOM. Dependencies reachable only through those peers are also excluded.

This is useful with [`autoInstallPeers`](../settings/peer-dependencies.md#autoinstallpeers) because peer dependencies are resolved into the lockfile and otherwise look the same as regular dependencies.

### --prod, -P, --production

Only include `dependencies` and `optionalDependencies`.

### --dev, -D

Start from the project's `devDependencies`. Include their optional dependencies unless optional dependencies are disabled.

### --no-optional

Don't include `optionalDependencies`.

### --optional

Include `optionalDependencies`.

### --filter &lt;package_selector\>

[Read more about filtering.](../filtering.md)
