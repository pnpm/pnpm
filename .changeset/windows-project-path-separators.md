---
"pnpm": patch
---

Fixed warnings that name a workspace project by its directory printing the directory with mixed path separators on Windows. The unsupported engine warning showed `C:\ws\packages/tools` for a project listed by a multi-segment pattern such as `packages/tools`. It now shows `C:\ws\packages\tools`.
