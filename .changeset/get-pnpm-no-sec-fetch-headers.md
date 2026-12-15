---
"pnpm": patch
"get-pnpm": patch
---

pnpm can now download its executable from an Azure Artifacts feed that has not yet cached the executable's package from its upstream. The download no longer sends `sec-fetch-*` request headers, which made Azure Artifacts answer with a 400 [#18949](https://github.com/pnpm/pnpm/issues/18949).
