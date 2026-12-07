---
"pnpm": minor
---

Added the `versioning.publishedPrivatePackages` setting. `pnpm version -r` treats the private packages it lists as published. It checks the registry for their first release and stores their changelog sections according to `versioning.changelog.storage`.
