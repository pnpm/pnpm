---
"pnpm": minor
---

Approving the build of a package that ships a `binding.gyp` now adds an optional `node` peer dependency for that package to `packageExtensions`, if the projects of the workspace use different Node.js versions. Each project then builds its own copy of the package with its own Node.js. `pnpm add node@runtime:<version>` adds the entry for every such approved build if the project gets another Node.js. Remove the entry if the package's build does not depend on the Node.js version.
