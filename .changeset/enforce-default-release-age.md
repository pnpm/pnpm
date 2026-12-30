---
"pnpm": major
---

pnpm now enforces the one-day minimum release age by default. If no matching version is old enough, interactive local npm installs ask for approval. Non-interactive installs, `crate:` dependencies, and resolution through a pnpr server fail without prompting. You can add an exception to `agePolicy.exclude`. Missing publication times still trigger a warning by default.

Set `agePolicy: {onFail: warn}` to restore the previous defaults. To allow younger releases without changing how pnpm handles missing publication times, set `agePolicy.onFail.noMatureVersion` to `warn`.
