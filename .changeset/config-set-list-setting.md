---
"pnpm": patch
---

`pnpm config set` now refuses a value the config file cannot hold, such as a plain value for the list setting `minimumReleaseAgeExclude`. The error shows the `--json` form to use. Before, pnpm wrote the value, and every later pnpm command failed to read the config file until the user edited it by hand.
