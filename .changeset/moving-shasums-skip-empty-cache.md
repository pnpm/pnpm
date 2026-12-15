---
"pnpm": patch
---

pnpm no longer caches a Python release list that has no checksums, such as a mirror's maintenance page. Before, pnpm reused that page for up to 24 hours when it looked for a Python interpreter to install [#19010](https://github.com/pnpm/pnpm/issues/19010).
