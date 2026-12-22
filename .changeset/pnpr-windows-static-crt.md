---
"@pnpm/pnpr": patch
---

The Windows `pnpr` binaries now start on machines without the Visual C++ Redistributable. They previously exited with `STATUS_DLL_NOT_FOUND` because the Visual C++ runtime DLL was missing [#18983](https://github.com/pnpm/pnpm/issues/18983).
