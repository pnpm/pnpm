## 0.1.0-alpha.24

pnpr 0.1.0-alpha.24 adds `immutableTarballs` for npm upstreams. The registry clock now sets publish times, so a publisher can no longer backdate a release to get past `minimumReleaseAge`. The `pnpr` npm package now runs on Windows, and hosted packuments, OCI pushes, and Python project pages are faster.

### Minor Changes

- Set `immutableTarballs: true` on an npm upstream to serve cached tarballs without refreshing expired package metadata [#18652](https://github.com/orgs/pnpm/discussions/18652).

### Patch Changes

#### Security

- pnpr now ignores the `time` field of a publish request and of a package-document update. The registry clock sets each new version's publish time and the package's `created` and `modified` times, so a publisher can no longer backdate a release to get past `minimumReleaseAge` [#18974](https://github.com/pnpm/pnpm/issues/18974).

- The npm attestations endpoint now refuses an upstream package version that `minimumReleaseAge` holds back or that the OSV database marks vulnerable, as the tarball routes do [#18976](https://github.com/pnpm/pnpm/issues/18976).

- The `@pnpm/pnpr` npm package now looks for its native binary only in the platform package installed with it. It no longer runs a platform package found in a `node_modules` directory of a parent project [#18981](https://github.com/pnpm/pnpm/issues/18981).

- The `pnpr` launcher that runs when the native binary was not installed no longer takes the commands that resolve its symlinks from a `node_modules` or relative `PATH` entry. It also stops after 40 symlink hops [#19012](https://github.com/pnpm/pnpm/issues/19012).

#### Installing and running pnpr

- `pnpr` installed from npm now runs on Windows, also when build scripts are skipped [#18982](https://github.com/pnpm/pnpm/issues/18982).

- The Windows `pnpr` binaries now start on machines without the Visual C++ Redistributable. They previously exited with `STATUS_DLL_NOT_FOUND` because the Visual C++ runtime DLL was missing [#18983](https://github.com/pnpm/pnpm/issues/18983).

- pnpr now rejects names that Windows would not store as distinct directories. A hosted registry `namespace`, or a pipeline run's organization or workspace, can no longer end with `.`. These names, and pipeline run IDs, can no longer be a Windows device name such as `con`. A config that uses such a name now fails to load, and pipeline runs recorded under such a name are no longer listed or served [#19016](https://github.com/pnpm/pnpm/issues/19016).

- The Docker images are now built on the current Debian and Alpine base images [#18933](https://github.com/pnpm/pnpm/issues/18933).

#### Publishing, uploads, and vulnerability matching

- An OSV range with a version bound pnpr cannot parse is now skipped as a whole. Before, a malformed `fixed` or `last_affected` bound left the range open-ended, so every later version of the package was reported as vulnerable [#18978](https://github.com/pnpm/pnpm/issues/18978).

- pnpr now matches package versions against an OSV record's `last_known_affected_version_range`. A record that lists only this range is no longer ignored [#18977](https://github.com/pnpm/pnpm/issues/18977).

- pnpr now accepts an OCI manifest push whose `Content-Type` header carries parameters such as `charset=utf-8` or uses different letter case [#19015](https://github.com/pnpm/pnpm/issues/19015).

- The Maven repository now rejects a snapshot `maven-metadata.xml` upload whose `<lastUpdated>` is not a `yyyyMMddHHmmss` timestamp. MySQL refused or truncated a value longer than 32 bytes, while SQLite and PostgreSQL stored it [#19018](https://github.com/pnpm/pnpm/issues/19018).

- pnpr now rejects a Python wheel upload whose filename has an empty or malformed Python, ABI, or platform tag, or a build tag that does not start with a digit [#18980](https://github.com/pnpm/pnpm/issues/18980).

- pnpr now rejects an `auth.scim.token` shorter than 32 characters after trimming surrounding whitespace, as it does for `metrics.token`. A router built in code also rejects a short SCIM token at startup. A configured SCIM token with surrounding whitespace now authenticates the identity provider [#19019](https://github.com/pnpm/pnpm/issues/19019).

- With the libSQL auth backend, a database constraint failure other than a duplicate, such as a `NOT NULL` or `CHECK` failure, is now reported as a database error. pnpr reported it as a taken username or email [#19017](https://github.com/pnpm/pnpm/issues/19017).

#### Performance

- A repeated read of a hosted packument now reuses the rendered response without hashing the stored document. Warm reads of large hosted packuments use less CPU [#19045](https://github.com/pnpm/pnpm/issues/19045).

- Repeated hosted OCI manifest, tag list, and referrer requests are faster. The registry keeps recently read repository documents parsed in memory and reuses them while the repository is unchanged. Hosted Cargo, PyPI, and Maven reads use the same cache [#19051](https://github.com/pnpm/pnpm/issues/19051).

- Hosted package search on pnpr answers faster in large registries. A `maintainer:` search and the page of results now read several package documents in parallel. A name search now sorts only the names that match [#19046](https://github.com/pnpm/pnpm/issues/19046).

- Sped up Python Simple API project pages. A JSON page for a hosted project with 4,000 files now renders in about a third of the time. Repeat reads of a hosted package no longer scan its file or version rows in the metadata database [#19049](https://github.com/pnpm/pnpm/issues/19049).

- Python package uploads use less memory and parse faster. pnpr now reads multipart upload fields directly from the request buffer without copying the archive or compiling a regular expression per request [pnpm/tasks#347](https://github.com/pnpm/tasks/issues/347).

- A publish that references a staged archive now streams the archive from storage. The registry no longer reads the whole archive into memory, so concurrent publishes of large staged archives no longer raise memory use by up to 100 MiB per archive [#19039](https://github.com/pnpm/pnpm/issues/19039).

- pnpr now decompresses each published tarball once while checking it. For a registry that stores `.tgz` files, checking a 38 MB tarball takes about 20% less time [#19056](https://github.com/pnpm/pnpm/issues/19056).

- pnpr now remembers that tens of thousands of hosted archives passed their integrity check, so large catalogs no longer download and hash the same archives again. pnpr also runs one archive integrity check per CPU core, and at least four at a time [#19053](https://github.com/pnpm/pnpm/issues/19053).

- Pushing an OCI manifest or index that references thousands of blobs is faster. pnpr now checks each referenced blob once [#19060](https://github.com/pnpm/pnpm/issues/19060).

- Container image pushes to a registry on S3 storage are faster. Completing an upload no longer downloads the chunks that the same replica received, and large layers upload to S3 in parallel parts [#19047](https://github.com/pnpm/pnpm/issues/19047).

- pnpr reuses its SQLite read connections when many requests arrive at once. A burst of reads no longer opens and closes a connection for each read. Verifying an OIDC workload credential no longer rebuilds the verifier on every request [#19059](https://github.com/pnpm/pnpm/issues/19059).

- pnpr uses less CPU when it serves cached tarballs and OCI layers from disk. It no longer zero-fills a new 64 KiB buffer for every chunk it reads [#19058](https://github.com/pnpm/pnpm/issues/19058).

- The pnpr resolver answers a request from its resolution cache without copying the cached lockfile [#19057](https://github.com/pnpm/pnpm/issues/19057).

- pnpr now looks up the shared build artifacts of up to 16 dependencies at a time. An install that checks the artifact cache for many dependencies no longer waits for one object storage round trip after another [#19048](https://github.com/pnpm/pnpm/issues/19048).

- Sped up uncached lockfile verification during `pnpm install` when no supply-chain policy such as `minimumReleaseAge` or `trustPolicy` applies to registry packages [pnpm/tasks#330](https://github.com/pnpm/tasks/issues/330).
