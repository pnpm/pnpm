---
"pnpm": patch
---

Long-lived processes that resolve npm dependencies now bound the in-memory semver range cache instead of retaining every distinct range string indefinitely.
