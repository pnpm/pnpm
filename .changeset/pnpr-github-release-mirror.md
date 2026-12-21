---
"@pnpm/pnpr": minor
---

A `files` upstream with `api: github` now mirrors GitHub releases. pnpr serves release assets, repository files, and the release and tag lists of the GitHub API. pnpr checks an asset against the digest GitHub reports for it and caches it. An asset without a reported digest is passed through unchecked and not cached.
