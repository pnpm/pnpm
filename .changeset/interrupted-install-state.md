---
"pnpm": patch
---

An install that runs after an interrupted install no longer reports the project up to date. It relinks the dependencies the interrupted install changed to the versions in its lockfile [#18778](https://github.com/pnpm/pnpm/issues/18778).
