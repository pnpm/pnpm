---
"pnpm": patch
---

`pnpm add -g <directory>` and Git dependencies now read `package.yaml` and `package.json5` manifests. Git dependencies with these manifests run their preparation scripts. Global packages with these manifests also expose their declared binaries [pnpm/tasks#220](https://github.com/pnpm/tasks/issues/220).
