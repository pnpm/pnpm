---
"pnpm": patch
---

`pnpm pack` and `pnpm publish` no longer zero-pad brace range values because the step has a leading zero. In `files`, `.npmignore`, and `.gitignore`, `part{1..10..02}.js` now matches `part1.js` and `part3.js`, as in Bash.
