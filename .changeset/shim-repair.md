---
"pnpm": minor
---

Added `pnpm shim repair`. It makes existing project-aware global shims run the current pnpm after an upgrade through Homebrew or another external installer, and restores shims whose executable is missing. Shim targets and settings stay unchanged.
