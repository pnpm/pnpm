---
id: fetch
title: pnpm fetch
---

Fetch packages from a lockfile into virtual store, package manifest is ignored.
A missing package manifest is not created.

`pnpm fetch` requires `pnpm-lock.yaml` and does not update it. Fetch uses the resolution settings in the lockfile even when the workspace configuration and pnpmfile are absent. When the project pins a pnpm version that commands would switch to, `pnpm fetch` also downloads that pnpm into the store, so a later `pnpm install --offline` finds it.

`pnpm fetch` skips local directory dependencies, such as `file:` directories and injected workspace packages. Their own dependencies are still fetched, and `pnpm install` copies the directories once their sources are present.

## Workspaces

Use [`--filter`](../filtering.md) or `--filter-prod` to fetch only the packages that a `pnpm install` with the same filter needs. That includes the workspace root's dependencies. With [`sharedWorkspaceLockfile: false`](../workspaces.md#sharedworkspacelockfile), use `pnpm -r fetch` to fetch packages from each project's lockfile.

When the workspace uses a [shared lockfile](../workspaces.md#sharedworkspacelockfile), you may filter by path and graph selectors such as `./packages/app` or `{packages/app}...` without any `package.json` manifests present.
Package-name selectors still require the projects' package manifests to be present.

## Usage scenario

This command is specifically designed to improve building a docker image.

A typical Dockerfile for a project using pnpm looks like this (see also
[Working with Docker](../docker.md)):

```dockerfile title="Dockerfile"
FROM ghcr.io/pnpm/pnpm:12

RUN pnpm runtime set node 22 -g

WORKDIR /app

# Files required by pnpm install. Leave out .pnpmfile.mjs if the project has none,
# because COPY fails on a missing source.
COPY package.json pnpm-lock.yaml pnpm-workspace.yaml .pnpmfile.mjs ./

# If you patched any package, include patches before install too
COPY patches patches

RUN pnpm install --frozen-lockfile --prod

# Bundle app source
COPY . .

EXPOSE 8080
CMD [ "node", "server.js" ]
```

As long as there are no changes to `package.json`, `pnpm-lock.yaml`, `pnpm-workspace.yaml`,
`.pnpmfile.mjs`, docker build cache is still valid up to the layer of
`RUN pnpm install --frozen-lockfile --prod`, which cost most of the time
when building a docker image.

However, `package.json` files change often without changing dependencies, for
example on version bumps or edits to `scripts`. A Dockerfile for a monorepo
also has to copy every workspace `package.json` into the image.

`pnpm install` also needs every file that your own `postinstall` scripts use,
which makes a cache miss more likely.

For example, a Dockerfile that builds a monorepo project without `pnpm fetch` might look like:

```dockerfile title="Dockerfile"
FROM ghcr.io/pnpm/pnpm:12

RUN pnpm runtime set node 22 -g

WORKDIR /app

# Files required by pnpm install. Leave out .pnpmfile.mjs if the project has none,
# because COPY fails on a missing source.
COPY package.json pnpm-lock.yaml pnpm-workspace.yaml .pnpmfile.mjs ./

# If you patched any package, include patches before install too
COPY patches patches

# for each sub-package, we have to add one extra step to copy its manifest
# to the right place, as docker have no way to filter out only package.json with
# single instruction
COPY packages/foo/package.json packages/foo/
COPY packages/bar/package.json packages/bar/

# Runtimes supporting Dockerfile 1.20+ syntax (`# syntax=docker/dockerfile:1`)
# can use `COPY --parents` to copy multiple manifests without enumerating them,
# but this still invalidates caches if any package.json file in the workspace
# is modified
COPY --parents packages/*/package.json ./

# We also need to copy in anything needed to run our own `postinstall` scripts,
# further increasing the likelihood of a cache miss
COPY packages/foo/postinstall-scripts packages/foo/postinstall-scripts
COPY packages/foo/src packages/foo/src

RUN pnpm install --frozen-lockfile --prod

# Bundle app source
COPY . .

EXPOSE 8080
CMD [ "node", "server.js" ]

```
As you can see, the Dockerfile has to be updated when you add or remove
sub-packages, and there are many scenarios where the Docker layer cache
for the expensive `pnpm install` step cannot be reused across builds.

`pnpm fetch` solves these problems by loading packages
into the virtual store using only information from a lockfile and a configuration
file (`pnpm-workspace.yaml`).

```dockerfile title="Dockerfile"
FROM ghcr.io/pnpm/pnpm:12

RUN pnpm runtime set node 22 -g

WORKDIR /app

COPY pnpm-lock.yaml pnpm-workspace.yaml ./

# If you patched any package, include patches before running pnpm fetch
COPY patches patches

RUN pnpm fetch --prod --filter-prod '{packages/backend-api}...'


COPY . ./
RUN pnpm install --offline --prod --filter-prod '{packages/backend-api}...'


EXPOSE 8080
CMD [ "node", "server.js" ]
```

This works for both single-package and monorepo projects. For a single-package
project, omit `--filter-prod '{packages/backend-api}...'` and run
`pnpm fetch --prod` followed by `pnpm install --offline --prod`. `--offline`
forces pnpm not to communicate with the package registry as all needed packages
are already present in the virtual store.

As long as the lockfile and the workspace config do not change, Docker reuses
the `pnpm fetch` layer. Source changes invalidate the layers from `COPY . ./`
on, but the offline install that follows downloads nothing.

`pnpm-workspace.yaml` is optional. With it, pnpm finds the workspace root and
applies your workspace settings.

:::note

Local `file:` protocol dependencies are skipped during `pnpm fetch`, since they reference directories that may not be available at fetch time (e.g. in Docker builds).

:::

## Options

### --dev, -D

Only development packages will be fetched

### --prod, --production, -P

Development packages will not be fetched

### --ignore-pnpmfile

Don't run the hooks of the [pnpmfile](../pnpmfile.md).
