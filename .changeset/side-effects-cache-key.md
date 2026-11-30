---
"pnpm": minor
---

Added `sideEffectsCache.key`. It tells pnpm what the dependency builds of a project depend on, so builds made for different targets get their own side-effects cache entries in one store. `key.env` lists environment variables whose values pnpm hashes into the key, such as the `npm_config_runtime` that Electron projects set or the `NIX_CC` of a Nix shell. `key.excludeNodeVersion: true` leaves the Node.js major out of the key, for builds that target another runtime.
