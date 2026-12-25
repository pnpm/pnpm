## 0.1.0-alpha.25

pnpr 0.1.0-alpha.25 denies all access to a new hosted registry until you grant it, and removes the `$anonymous` grant subject. Check your grants before you upgrade. It can also mirror download servers and GitHub releases, and it carries a security fix for its SQLite databases.

### Minor Changes

- A new hosted registry now denies all access until a grant covers it. This applies to the `local` registry stored on first start, to `pnpr registries import`, and to the registry admin API. Before, a new hosted registry got a grant that let everyone read it, or every signed-in account for `local`, and let any signed-in account publish a new package name. Upstream registries keep their default grants.

  After you add a hosted registry, give a team or an account access to it with `pnpr grants import` or `PUT /-/pnpr/v0/admin/grants/{name}`. Accounts in `auth.admins` and `auth.registryAdmins` can now create teams and run `npm access grant` under a scope whose registry they cannot read. Replacing an upstream with a hosted registry of the same name now removes the upstream's grants.

  Existing grants do not change. To audit them, run `pnpr grants export` and look at each grant that names a hosted registry or `*`. `$all` with `read` makes its packages public. `$authenticated` admits every account on the server. `$owners` with `publish` lets any signed-in account publish a new package name.

- pnpr can now mirror download servers, such as the Node.js and Bun release servers. Declare an upstream with `ecosystem: files` and point pnpm's `tools` mirrors or node-gyp at it. With `checksums: SHASUMS256.txt`, pnpr verifies listed files against the upstream's checksums and caches them.

  With `api: github`, a `files` upstream mirrors GitHub releases. pnpr serves release assets, repository files, and the release and tag lists of the GitHub API. pnpr checks an asset against the digest GitHub reports for it and caches it. An asset without a reported digest is passed through unchecked and not cached.

### Patch Changes

- Removed the `$anonymous` grant subject. pnpr now refuses it in configuration, grant imports, and the grant endpoints. A stored grant that names `$anonymous` no longer gives access to callers without credentials, and pnpr logs a warning that names the grant.

  To keep those packages readable without signing in, give `read` to `$all`. This makes them public to everyone, so choose it only if you intend public access. Otherwise, remove the subject or use `$authenticated`.

  `pnpr grants import` now checks the file even when it matches the stored grants.

- pnpr's local SQLite databases now run SQLite 3.54.1, which fixes CVE-2026-119375. The libSQL backend gets the same fix. The bug let a database opened with a `-wal` file of a different page size return uninitialized memory.

- `minimumReleaseAge` now applies to every version the registry dates, even when the registry's `time` field leaves out other versions of the package. Before, one undated version turned off the check for the whole package. pnpm skips the check only when it picks an undated version, and prints a warning when it does [#19295](https://github.com/pnpm/pnpm/issues/19295).

- `pnpm install` now installs or reports a missing peer dependency of a package that is only reached through a dependency cycle. Such a peer was left out of `node_modules`, and `strictPeerDependencies` did not fail the install [#19314](https://github.com/pnpm/pnpm/issues/19314).

- pnpr now accepts a provenance bundle from `npm publish` when the bundle contains non-ASCII characters. npm declares the bundle's length in UTF-16 code units, and pnpr rejected it with a length mismatch [#19273](https://github.com/pnpm/pnpm/issues/19273).

- A `401` from a `cargo` registry that is not anonymously readable now carries `WWW-Authenticate: Cargo login_url="<base>/me"`, the URL `cargo` prints when it asks the user to log in.

- When `minimumReleaseAge` is too long for a version ever to be old enough, pnpr refuses its tarball with a message saying the version is never served. The message said the upstream records no publish time for the version before.
