---
"pnpm": minor
---

When a download from `https://github.com/<owner>/<repository>/releases/download/` still fails with a server error, `408`, or `429` after the retries, `pnpm install` now downloads the file through GitHub's API and checks it against the checksum in `pnpm-lock.yaml`. This covers `gh-release:` and `aqua:` tools, and runtimes released on GitHub such as Bun and Deno [#18884](https://github.com/pnpm/pnpm/discussions/18884).
