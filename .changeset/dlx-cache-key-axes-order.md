---
"pnpm": patch
---

dlx no longer reuses a cached install when the `supportedArchitectures` axes name the same platforms in a different order. The order decides which runtime archive the install takes when the machine is none of them, so each order gets its own cache entry.
