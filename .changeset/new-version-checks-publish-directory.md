---
"pnpm": patch
---

`pnpm publish --new-version` now checks every `publishConfig.directory` before it writes any `package.json`. A directory outside the package, or outside the workspace in a workspace, fails with `ERR_PNPM_INVALID_PUBLISH_DIRECTORY` and leaves every manifest unchanged [#18997](https://github.com/pnpm/pnpm/issues/18997).
