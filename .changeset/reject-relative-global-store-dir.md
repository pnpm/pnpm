---
"pnpm": major
---

A relative `storeDir` in the global `config.yaml` is now an error. Use an absolute path or one that starts with `~/`. `pnpm config set --global storeDir` refuses a relative path too [pnpm/tasks#290](https://github.com/pnpm/tasks/issues/290).
