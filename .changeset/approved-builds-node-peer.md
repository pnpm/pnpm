---
"pnpm": minor
---

Approving a build in a workspace whose projects use different Node.js versions now adds an optional `node` peer dependency for that package to `packageExtensions`. Each project then builds its own copy of the package with its own Node.js. `pnpm add node@runtime:<version>` adds the entry for every approved build if the project gets another Node.js. Remove the entry if the package's build does not depend on the Node.js version.
