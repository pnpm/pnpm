---
"pnpm": patch
---

Commands that edit `package.json5` now follow the trailing comma style of the file when they add an entry to a one-line object. They also keep the layout of a file that has an unquoted key such as `null_value`.
