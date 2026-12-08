---
id: env
title: "pnpm env"
---

pnpm 13 removed `pnpm env`. Use these commands instead:

| Removed | Use |
| --- | --- |
| `pnpm env use --global <version>` | [`pnpm runtime set node <version> -g`](./runtime.md#set) |
| `pnpm env remove --global <version>` | [`pnpm runtime unset node -g`](./runtime.md#unset) |
| `pnpm env list` | [`pnpm view node versions`](./view.md#nodejs) |

`pnpm runtime unset node -g` takes no version. It removes the global Node.js and every Node.js version that older pnpm versions installed.
