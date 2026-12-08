---
"pnpm": patch
---

An install that runs after an interrupted install now relinks the dependencies the interrupted install changed. Before, it could report the project up to date and keep the versions the interrupted install had linked [#18778](https://github.com/pnpm/pnpm/issues/18778).
