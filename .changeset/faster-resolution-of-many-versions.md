---
"pnpm": patch
"@pnpm/pnpr": patch
---

Sped up dependency resolution of packages that publish many versions. Among them are `react`, `react-dom`, `next`, `typescript`, `@types/node`, `tailwindcss`, `playwright`, `@typescript-eslint/parser`, `prisma`, and `@prisma/client`, each of which lists more than 2,000 versions.
