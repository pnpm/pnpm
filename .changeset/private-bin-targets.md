---
"pnpm": patch
---

Linking a package binary respects the install umask for group and other execute permissions. Repeated installs with a private umask can share the executable in the store.
