---
id: ignored-builds
title: pnpm ignored-builds
---

List the build decisions and the builds awaiting approval.

Since v12.30.0, this command is an alias of [`pnpm permissions list --capability=build`](./permissions.md#pnpm-permissions-list). It lists the packages allowed to build, the packages denied, and the packages whose build scripts the last install skipped.

pnpm prints a `file:`, `link:`, Git, or tarball dependency with the selector to pass to [`pnpm approve-builds`](./approve-builds.md), since a bare name cannot approve it. A selector that holds credentials or a query is hidden. pnpm shows its source without them and a short ID, which the interactive prompt shows too. Approve that dependency in the interactive prompt. To approve a build, use [`pnpm approve-builds`](./approve-builds.md).
