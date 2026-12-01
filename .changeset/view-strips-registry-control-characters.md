---
"pnpm": patch
---

`pnpm view` no longer prints control characters from registry metadata. Package names, descriptions, homepages, deprecation notes, keywords, bin entries, dist fields, dependencies, maintainers, dist-tags, and the publisher are stripped of terminal escape sequences, bidirectional overrides, and other invisible format characters before the summary or a selected field reaches the terminal. `--json` output keeps the metadata exactly as the registry returned it.
