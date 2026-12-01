---
"pnpm": minor
---

pnpm can install command-line tools such as jq, ripgrep, and the GitHub CLI from the archives their publishers release. `pnpm add gh@aqua:cli/cli` adds `"gh": "aqua:cli/cli@^2.106.0"` to `devDependencies`, and `pnpm install` links the tool's commands into `node_modules/.bin`. The tool's name is its name in the [aqua registry](https://github.com/aquaproj/aqua-registry). `pnpm-lock.yaml` records the download and its checksum for each platform. When GitHub reports no checksum for a release, pnpm records only the download for the platform it runs on.

A tool can only be listed in the `devDependencies` of a project. `pnx aqua:cli/cli` runs one without adding it.

A named registry can no longer be called `aqua`.
