---
id: file-mirrors
title: File mirrors
---

A `files` registry mirrors a download server, such as the Node.js or Bun
release servers. pnpr serves each file under the same path as the upstream and
caches it. A `files` registry is always an upstream.

```yaml title="registries.yaml"
registries:
  nodejs:
    type: upstream
    ecosystem: files
    url: https://nodejs.org/dist/
    public: true
    checksums: SHASUMS256.txt
  bun:
    type: upstream
    ecosystem: files
    url: https://github.com/oven-sh/bun/releases/download/
    public: true
    checksums: SHASUMS256.txt
```

`/files/~nodejs/v22.0.0/SHASUMS256.txt` serves
`https://nodejs.org/dist/v22.0.0/SHASUMS256.txt`. Set `defaultRegistry.files`
to also serve one registry under `/files/`. Read and cache grants cover the
whole registry.

## Checksums

`checksums` names the checksum file in each top-level directory of the
upstream. It lists the files under that directory, one
`<sha256>  <path>` line per file. pnpr checks a listed file against its
checksum and keeps it in the artifact cache.

Any other file is cached as metadata. pnpr refetches it after the metadata
freshness window, and refuses one larger than 16 MiB. Without `checksums`,
every file is handled this way.

The upstream supplies the checksums pnpr trusts. Use an HTTPS origin you trust.

## GitHub releases

With `api: github`, the upstream is GitHub's API, and pnpr serves release
files in GitHub's own layout:

```yaml title="registries.yaml"
registries:
  releases:
    type: upstream
    ecosystem: files
    url: https://api.github.com
    api: github
    headers:
      Authorization: Bearer ${GITHUB_TOKEN}
```

- `/files/~releases/<owner>/<repo>/releases/download/<tag>/<name>` serves a
  release asset. pnpr checks it against the SHA-256 digest that GitHub
  reports for it and keeps it in the artifact cache. An asset GitHub reports
  no digest for is streamed through without being cached.
- `/files/~releases/<owner>/<repo>/raw/<ref>/<path>` serves a file of the
  repository at a tag or commit.
- `/files/~releases/-/api/repos/<owner>/<repo>/...` serves the release and
  tag lists of a repository, and one release or tag by name. pnpr caches them
  as metadata.

A token in `headers` raises GitHub's rate limit for every pnpr client. pnpr
sends it only to the API.

## Use with pnpm

Point the pnpm [tool mirrors](https://pnpm.io/settings/cli#tools) at the
registry in the global configuration:

```yaml title="config.yaml"
tools:
  node:
    channels:
      release: https://pnpr.example.com/files/~nodejs/
  bun:
    mirror: https://pnpr.example.com/files/~bun
```

Set `channels.release` for Node.js. `mirror` appends `release/` to the
URL, which `https://nodejs.org/dist/` does not have.

For node-gyp, set the distribution URL in the build environment:

```sh
export npm_config_disturl=https://pnpr.example.com/files/~nodejs/
```
