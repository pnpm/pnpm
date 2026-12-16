---
"pnpm": patch
---

pnpm now reads `package.yaml` with YAML 1.2 rules, so only `true` and `false` are booleans. A dependency named `n`, `yes`, `off`, or another YAML 1.1 boolean word keeps its name when pnpm reads or rewrites the manifest. Previously it was read as `"true"` or `"false"` [#18964](https://github.com/pnpm/pnpm/issues/18964).

Like npm, pnpm now treats any truthy `private` value, such as `"yes"`, as private. `pnpm publish` refuses such a package, and recursive publishing and release planning skip it.
