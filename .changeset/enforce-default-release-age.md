---
"pnpm": major
---

pnpm now enforces the one-day minimum release age by default. If no version in the requested range is old enough, pnpm asks for approval. Non-interactive installs, including CI, fail without prompting. The same applies to `crate:` dependencies and resolution through a pnpr server. You can add an exception to `agePolicy.exclude`. Missing publication times still trigger a warning by default.

Set `agePolicy: {onFail: warn}` to restore the previous defaults. To allow younger releases without changing how pnpm handles missing publication times, set `agePolicy.onFail.noMatureVersion` to `warn`.
