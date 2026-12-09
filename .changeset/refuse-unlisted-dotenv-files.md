---
"pnpm": major
---

`pnpm pack` and `pnpm publish` now fail with `ERR_PNPM_PACK_UNLISTED_DOTENV` when the tarball would include a `.env` or `.env.<name>` file that the `files` field of `package.json` does not list by its path. Before, they only printed a warning, and a glob such as `.env*` in `files` also silenced it. `.env.example`, `.env.sample`, and `.env.template` are still packed [#7826](https://github.com/pnpm/pnpm/issues/7826).
