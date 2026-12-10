---
"pnpm": patch
---

`pnpm version -r` now keeps an intent file shared by packages released in separate runs until each earlier release's published notes or `CHANGELOG.md` contain its entry. Before, a published version without that entry let pnpm delete the file and lose the entry. For a package that publishes its notes to a separate registry, pnpm now checks that registry.
