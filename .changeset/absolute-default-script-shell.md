---
"pnpm": patch
---

Scripts now run with `/bin/sh` by default outside Windows. A dependency that ships a bin named `sh` can no longer replace the shell that runs other packages' lifecycle scripts.
