---
"pnpm": patch
---

pnpm now links bins whose shebang attaches the interpreter to `env -S`, such as `#!/usr/bin/env -Snode` [#19026](https://github.com/pnpm/pnpm/issues/19026).
