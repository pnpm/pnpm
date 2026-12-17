---
"pnpm": patch
---

`pnpm config set` now saves a plain value for a list setting, such as `minimumReleaseAgeExclude` or `trustPolicyExclude`, as a list with that one entry. Before, it saved the value as a string, and every later pnpm command failed to read the config file until the user edited the setting by hand.
