---
"pnpm": patch
---

Engine, peer dependency, and lockfile range checks now read ranges the way npm's `semver` does. A range npm rejects, such as `* || latest`, no longer matches every version, and spellings npm accepts, such as `==*` and `1.2+build`, now match [#18943](https://github.com/pnpm/pnpm/issues/18943).
