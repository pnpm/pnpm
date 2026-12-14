---
id: ignored-builds
title: pnpm ignored-builds
---

List the builds that do not run: the denied ones and the ones awaiting approval.

Since v12.30.0, this command is an alias of [`pnpm permissions list --capability=build --status=denied,pending`](./permissions.md#pnpm-permissions-list). It lists the packages denied with `build: false` in [`permissions`](../settings/build.md#permissions) or `false` in the deprecated [`allowBuilds`](../settings/build.md#allowbuilds), and the packages whose build scripts the last install skipped.

pnpm prints a `file:`, `link:`, Git, or tarball dependency with the selector to pass to [`pnpm approve-builds`](./approve-builds.md), since a bare name cannot approve it. A selector that holds credentials or a query is hidden, and pnpm shows its source without them. Approve that dependency in the interactive prompt. To approve a build, use [`pnpm approve-builds`](./approve-builds.md).
