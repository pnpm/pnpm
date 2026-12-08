---
"pnpm": patch
---

pnpm no longer adds group and other execute permissions to a package binary when the umask excludes them. Repeated installs under a private umask, such as `077`, now reuse the binaries they added to the store and no longer copy them.
