---
id: ignored-builds
title: pnpm ignored-builds
---

List the build decisions and the builds awaiting approval.

Since v12.30.0, this command is an alias of [`pnpm permissions list --capability=build`](./permissions.md#pnpm-permissions-list). It lists the packages allowed to build, the packages denied, and the packages whose build scripts the last install skipped.

Each package is printed under the key it takes in [`allowBuilds`](../settings/build.md#allowbuilds). To approve a build, use [`pnpm approve-builds`](./approve-builds.md).
