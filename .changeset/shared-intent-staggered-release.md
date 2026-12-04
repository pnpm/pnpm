---
"pnpm": patch
---

`pnpm version -r` now deletes an intent file whose packages released in separate runs when `versioning.changelog.storage` is `registry`. Such a file was kept forever.
