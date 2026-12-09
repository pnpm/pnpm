## 0.1.0-alpha.23

pnpr 0.1.0-alpha.23 adds a Maven repository and applies `minimumReleaseAge` to npm upstream registries. Browser sessions now last 30 days for reads, and the container image serves the web UI. It carries a security fix for a stack overflow that crafted JSON could trigger.

### Minor Changes

- The `ghcr.io/pnpm/pnpr` container image now includes the web UI and serves it at `/-/ui/` without a `ui.dir` setting. The new `--ui-dir` flag and `PNPR_UI_DIR` environment variable override `ui.dir`. The image sets `PNPR_UI_DIR`, so a container that served a mounted UI through `ui.dir` must set `PNPR_UI_DIR` to that directory instead.

- A browser session now authenticates reads for 30 days, so installs do not need a new sign-in every hour. The new `auth.oidc[].login.sessionLifetime` setting changes that time. Writes still need a sign-in from the last hour. pnpr answers a later write with a web login, which `pnpm` and `npm` complete before they repeat the request [#18648](https://github.com/pnpm/pnpm/discussions/18648).

  pnpr now keeps browser sessions in its database. A session outlives a restart and reaches every replica. Signing out, changing the password, or deprovisioning the user ends the session on every replica.

  An account now holds at most 16 browser sessions on one pnpr process, and a process 16,384. A sign-in past either limit ends the session that expires first.

- Added Maven 2 repository support under `/maven/` and `/maven/~<name>/` for hosted artifact publishing, immutable releases, `-SNAPSHOT` updates, `maven-metadata.xml`, sidecar checksums, package ownership, batch publish via `PUT /-/pnpr/v0/publish`, and SHA-verified upstream proxying.

- An npm upstream registry accepts `minimumReleaseAge` and `minimumReleaseAgeExclude`. Versions published more recently than the minimum age are hidden from the package metadata, and their tarballs are refused. A dist-tag that pointed to a hidden version moves to the version it pointed to at the cutoff when pnpr recorded it, and otherwise to an older version by the rule pnpm applies for its own `minimumReleaseAge`. With OSV checks on, the exact version an advisory names as its fix is served at any age [#17964](https://github.com/orgs/pnpm/discussions/17964).

- pnpr now signs a publication statement for each hosted npm version it publishes, served beside the acceptance statement at the record's evidence route. The statement names the introducing publication and how its principal authenticated, such as a user token, an interactive session, or an OIDC workload. It also names the approver of a staged version. Versions published before this release get no publication statement, and a caller sees it only if they may read every package of the publication.

- Delegated resolution now accepts scoped package patterns with exact versions in `minimumReleaseAgeExclude` and `trustPolicyExclude`.

- The shared side-effects cache accepts compatibility tags without the Node.js dimension, such as `pnpm:v1:linux-x64-glibc2.44`. pnpm publishes and looks up these tags for a project that sets `sideEffectsCache.key.excludeNodeVersion`.

- pnpr's Prometheus metrics now report resolution cache hits, misses, and stores. Hits and stores are split by whether the cached resolution is public or private. They also count pnpr's tarball routing decisions, by whether each tarball URL points at the upstream registry, the install gateway, or a package pnpr hosts.

### Patch Changes

#### Security

- Fixed a stack overflow in pnpm and pnpr that crafted JSON, such as a malicious registry response, could trigger by bypassing the JSON nesting limit ([RUSTSEC-2026-0650](https://rustsec.org/advisories/RUSTSEC-2026-0650)).

- pnpm and pnpr now read every package tarball the way npm does, or refuse it. A tarball whose headers npm could read differently, such as one with a malformed PAX header, could install different files with pnpm than with npm.

  They now read these forms as npm does:

  - a tar that continues into a second gzip member
  - a header whose checksum runs into its type field
  - a header after a single zero block
  - a directory entry with a nonzero size
  - a PAX header that sets one key twice
  - contiguous file entries

  Like npm, they ignore data after the end-of-archive marker.

- The web UI now serves its Inter font itself and no longer loads it from Google Fonts. Its Content Security Policy allows fonts from pnpr only.

#### Errors and crashes

- Fixed occasional `500` errors with the code `ERR_PNPR_LIBSQL` on writes to a Turso database, such as a publish, that arrived about 5 seconds after the previous database request. pnpr no longer reuses a database connection that Turso may be closing.

- Fixed a shared build artifact blob upload occasionally failing with 502 Bad Gateway on Windows when several publishers uploaded the same blob at once to a registry that stores artifacts on the local filesystem.

- Fixed `pnpr verify` crashing on a stored version whose `integrity` is empty. It now reports that version's tarball as corrupted.

- `pnpr` commands such as `pnpr grants export` and `pnpr registries export` now log to stderr. A redirected export no longer starts with a log line, so `pnpr grants import` and `pnpr registries import` accept the file.

#### Speed and size

- Sped up dependency resolution of packages that publish many versions. Among them are `react`, `react-dom`, `next`, `typescript`, `@types/node`, `tailwindcss`, `playwright`, `@typescript-eslint/parser`, `prisma`, and `@prisma/client`, each of which lists more than 2,000 versions.

- pnpr serves repeated requests for a cached upstream tarball without reading and parsing the package metadata again while that metadata is fresh and unchanged.

- `pnpm install` now caches the release records of access-gated packages from registries declared `serverType: pnpr`, so later installs do not fetch them again. An online install reuses such a record only after it has checked read access with the registry. An offline install reuses it without a check. Each record stays in the cache namespace of the caller that fetched it. pnpr now marks finished release records of access-gated packages `immutable` [pnpm/tasks#244](https://github.com/pnpm/tasks/issues/244).

- The pnpr binary is 11 to 14 MB smaller on Linux and macOS. It no longer includes the symbol names that only debuggers use.

#### Configuration

- When pnpr listens on port 0, the default public URL uses the port assigned by the OS. Wrappers can read the bound address from the JSON log event named `listening`.

- pnpr now treats an empty `XDG_CONFIG_HOME` or `LOCALAPPDATA` as unset when it looks for its global `config.yaml`.
