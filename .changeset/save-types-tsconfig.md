---
"pnpm": major
---

`pnpm add` now saves available `@types/*` packages in `devDependencies` in TypeScript projects. pnpm treats a project as TypeScript if its directory or the workspace root contains a `tsconfig.json`. Set `saveTypes` to `true` or `false`, or pass `--save-types` or `--no-save-types`, to choose for every project.
