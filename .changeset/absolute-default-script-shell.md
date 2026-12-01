---
"pnpm": patch
---

Scripts now run with `/bin/sh` by default outside Windows, or `/system/bin/sh` on Android. A dependency that ships a bin named `sh` can no longer replace the shell that runs other packages' lifecycle scripts.
