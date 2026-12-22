---
"@pnpm/dependency-path": patch
"pnpm": patch
---

Two URL or local-path dependencies no longer share one virtual store directory when their escaped names would coincide. This happens when one path has a `/` where the other has a `+`, `#`, `:`, `(`, or another character the name escapes, when one carries a peer-dependency suffix the other spells literally, or when one imitates another's hashed directory name. The directory name is now derived from the original dependency path in these cases, so distinct dependencies keep distinct directories and cannot be reached through one another's alias. Such a dependency, including a git dependency pinned with `#`, gets a hash suffix on its directory name, so the first install after upgrading re-links it. The lockfile is unchanged.
