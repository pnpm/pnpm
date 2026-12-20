---
"pnpm": minor
---

A `pypi:<name>@<specifiers>` entry of `devDependencies` now installs a Python distribution as a tool, such as `"pre-commit": "pypi:pre-commit@>=4,<5"`. pnpm installs the distribution from wheels into an environment of its own and links its commands into `node_modules/.bin`. `pnpm add --save-tool pypi:pre-commit` adds the entry, and `pnx pypi:<name>` runs a tool without adding it. `python.enabled` does not need to be set.

`pypi` can no longer be the alias of a named registry.
