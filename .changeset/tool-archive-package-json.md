---
"pnpm": patch
---

A `gh-release:` or `aqua:` tool now gets its commands linked into `node_modules/.bin` even when its archive contains a `package.json`, such as a `docs/package.json` in a flat archive [#18810](https://github.com/pnpm/pnpm/issues/18810).
