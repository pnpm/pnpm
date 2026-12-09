---
"pnpm": major
---

`pnpm pack` and `pnpm publish` now fail with `ERR_PNPM_PACK_UNLISTED_DOTENV` when the tarball would include a `.env` or `.env.<name>` file that the `files` field of `package.json` does not name. Before, they only printed a warning. `.env.example`, `.env.sample`, and `.env.template` are still packed [#7826](https://github.com/pnpm/pnpm/issues/7826).
