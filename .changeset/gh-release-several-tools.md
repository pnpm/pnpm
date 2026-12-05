---
"pnpm": patch
---

When several release assets fit a platform, a `gh-release:` dependency now prefers the ones whose names start with the dependency's name. A repository that releases several tools side by side can be installed once per tool, each under the tool's name.
