---
"pnpm": major
---

An override now also applies to a dependency that installs the overridden package under an `npm:` alias. With `overrides: { foo: "2.0.0" }`, a dependency declared as `"foo-cjs": "npm:foo@^1.0.0"` resolves `foo@2.0.0` under the same alias. Earlier, an override matched such a dependency only by the alias name, so a vulnerable version installed under an alias stayed in place.

An override that names the alias takes precedence. To keep an aliased copy on its own version, add an override for the alias, such as `foo-cjs: "npm:foo@1.9.0"` [#18903](https://github.com/pnpm/pnpm/issues/18903).
