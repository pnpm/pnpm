---
"pnpm": major
---

pnpm now caches a dependency build that changes no files in its package, as it caches any other build. Another install on the same machine reuses the package and does not run its scripts.

A build whose effect lands outside its package no longer runs in every project. For example, `simple-git-hooks` now sets up git hooks only in the first project on the machine that installs it. pnpm prints no warning for the other projects. List such packages in `sideEffectsCache.exclude` to build them in every project:

```yaml
sideEffectsCache:
  exclude:
    - simple-git-hooks
```
