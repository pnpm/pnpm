---
"pnpm": patch
---

`pnpm run "/<regex>/"` now reads `\u{...}` the way JavaScript does for a regular expression without the `u` flag. A selector such as `"/^\u{61}$/"` no longer matches a script named `a`. Use `\u0061` to match a character by its code.
