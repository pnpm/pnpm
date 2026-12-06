---
"pnpm": patch
"@pnpm/pnpr": patch
---

Sped up dependency resolution under `minimumReleaseAge`, which is on by default, and in `--offline` installs. When a dist-tag points at a version that is too new, pnpm finds its replacement by walking the package's versions from the highest down. It checks a version for deprecation only until it reaches one that qualifies. The suggestion printed for a deprecated version is found the same way. Offline installs check the store only for versions in the requested range, using the parsed versions pnpm already holds. pnpm also reads the version and publish-time formats the npm registry writes without a general-purpose parser.
