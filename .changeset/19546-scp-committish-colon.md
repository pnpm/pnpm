---
"pnpm": patch
---

Fixed parsing of SCP-style git SSH URLs that contain a colon in the fragment, such as `git@github.com:owner/repo#semver:^1.0.0` and `git@github.com:owner/repo#path:packages/a` [#19546](https://github.com/pnpm/pnpm/issues/19546).
