---
"@pnpm/pnpr": patch
---

Python package uploads use less memory and parse faster. pnpr now reads multipart upload fields directly from the request buffer without copying the archive or compiling a regular expression per request [pnpm/tasks#347](https://github.com/pnpm/tasks/issues/347).
