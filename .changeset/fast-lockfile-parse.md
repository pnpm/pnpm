---
"pnpm": patch
---

Parsing a large `pnpm-lock.yaml` is about twice as fast. The regular block YAML the lockfile is written in is now read by a fast line-oriented parser, with the general YAML parser still handling anything unusual.
