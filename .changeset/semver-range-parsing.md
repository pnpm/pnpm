---
"@pnpm/config.deps-installer": patch
"@pnpm/config.version-policy": patch
"@pnpm/core": patch
"@pnpm/default-reporter": patch
"@pnpm/dependency-path": patch
"@pnpm/git-resolver": patch
"@pnpm/hooks.read-package-hook": patch
"@pnpm/license-scanner": patch
"@pnpm/link-bins": patch
"@pnpm/lockfile.fs": patch
"@pnpm/lockfile.merger": patch
"@pnpm/lockfile.verification": patch
"@pnpm/manifest-utils": patch
"@pnpm/node.resolver": patch
"@pnpm/npm-resolver": patch
"@pnpm/outdated": patch
"@pnpm/package-is-installable": patch
"@pnpm/package-requester": patch
"@pnpm/patching.config": patch
"@pnpm/plugin-commands-env": patch
"@pnpm/plugin-commands-licenses": patch
"@pnpm/plugin-commands-patching": patch
"@pnpm/plugin-commands-rebuild": patch
"@pnpm/registry.pkg-metadata-filter": patch
"@pnpm/resolve-dependencies": patch
"@pnpm/resolve-workspace-range": patch
"@pnpm/resolving.bun-resolver": patch
"@pnpm/resolving.deno-resolver": patch
"@pnpm/reviewing.dependencies-hierarchy": patch
"@pnpm/semver.peer-range": patch
"@pnpm/tools.plugin-commands-self-updater": patch
"pnpm": patch
---

Updated `semver` to 7.8.6 to prevent excessive CPU use when parsing crafted version ranges [CVE-2026-137201](https://github.com/advisories/GHSA-rfgr-cjwv-66j6).
