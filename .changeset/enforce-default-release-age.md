---
"pnpm": major
---

pnpm now enforces the one-day minimum release age by default. If no matching version is old enough, pnpm asks for approval when it can prompt. Non-interactive installs, `--dry-run`, `crate:` dependencies, and resolution through a pnpr server fail without prompting. You can add an exception to `agePolicy.exclude`. Missing publication times still trigger a warning by default.

Set `agePolicy: {onFail: warn}` to restore the previous defaults. To allow younger releases without changing how pnpm handles missing publication times, set `agePolicy.onFail.noMatureVersion` to `warn`.
