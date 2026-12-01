---
"pnpm": patch
---

`pnpm view` no longer prints control characters from registry metadata. Package names, descriptions, homepages, deprecation notes, keywords, bin entries, dist fields, dependencies, maintainers, dist-tags, and the publisher are stripped of control characters and invisible formatting characters before the summary or a selected field reaches the terminal. In the summary and when several fields are selected, line breaks and tabs inside a value become spaces, so a multi-line description keeps its words apart. `--json` output keeps the metadata exactly as the registry returned it.
