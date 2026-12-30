# @pnpm/semver.peer-range

## 1000.0.1

### Patch Changes

- 0388517: Updated `semver` to 7.8.6 to prevent excessive CPU use when parsing crafted version ranges [CVE-2026-137201](https://github.com/advisories/GHSA-rfgr-cjwv-66j6).

## 1000.0.0

### Major Changes

- e8c2b17: Prevent `overrides` from adding invalid version ranges to `peerDependencies` by keeping the `peerDependencies` and overriding them with prod `dependencies` [#8978](https://github.com/pnpm/pnpm/issues/8978).
