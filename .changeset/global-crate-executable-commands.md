---
"pnpm": patch
---

On Windows, the commands of a crate installed with `pnpm add -g crate:<name>` are now executables. They were `.cmd` scripts, which Cargo cannot run as a subcommand and rustc cannot run as a linker. `pnpm update -g` replaces the scripts of an existing install.
