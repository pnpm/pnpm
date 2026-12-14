---
"pnpm": minor
---

An npm package in `devDependencies` can be installed as a tool by setting `dependenciesMeta.<name>.tool` to `true`, or with `pnpm add --save-tool <name>`. pnpm links only the tool's commands into `node_modules/.bin`, so the project's code cannot import it, and hoists nothing the tool depends on. Unless `frozenStore` or `symlink: false` is set, the tool and its dependencies are installed into the global virtual store, so projects that use the same tool share one copy. The hoisted linker installs a tool like any other dependency [#18923](https://github.com/pnpm/pnpm/pull/18923).
