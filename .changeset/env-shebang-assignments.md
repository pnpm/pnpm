---
"pnpm": patch
---

A bin whose shebang sets environment variables, such as `#!/usr/bin/env -S NODE_NO_WARNINGS=1 node`, now gets those variables, and the interpreter flags after them, when it runs through `node_modules/.bin`, `pnpm exec`, or a global command. A `NODE_OPTIONS` that the shebang sets is added to the options pnpm passes [#5170](https://github.com/pnpm/pnpm/issues/5170).
