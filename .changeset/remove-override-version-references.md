---
"pnpm": major
---

An `overrides` value that starts with `$`, such as `"$foo"`, now fails with `ERR_PNPM_OVERRIDE_VERSION_REFERENCE`. Define the version in a catalog and reference it with `catalog:` from both the dependency and the override.
