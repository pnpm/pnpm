# @pnpm/run-npm

## 1000.1.2

### Patch Changes

- 7fa4802: Updated `cross-spawn` to 7.1.2. On Windows, a crafted argument passed to a batch file such as `npm.cmd` could run arbitrary commands [GHSA-ghv9-86vm-4v8m](https://github.com/advisories/GHSA-ghv9-86vm-4v8m).

## 1000.1.1

### Patch Changes

- f733456: Reverted change related to setting explicitly the npm config file path, which caused regressions.

## 1000.1.0

### Minor Changes

- c6cbb25: Explicitly tell `npm` the path to the global `rc` config file.

## 7.0.0

### Major Changes

- 43cdd87: Node.js v16 support dropped. Use at least Node.js v18.12.

### Patch Changes

- e70a829: The npm CLI executed from pnpm should not use Corepack [#7747](https://github.com/pnpm/pnpm/pull/7747).

## 6.1.0

### Minor Changes

- 5a5e42551: Allow to set custom env.
- 5a5e42551: Allow using token helpers in `pnpm publish` [#7316](https://github.com/pnpm/pnpm/issues/7316).

## 6.0.0

### Major Changes

- eceaa8b8b: Node.js 14 support dropped.

## 5.0.0

### Major Changes

- f884689e0: Require `@pnpm/logger` v5.

## 4.0.1

### Patch Changes

- 9177ddbc9: If running npm errors, throw an error.

## 4.0.0

### Major Changes

- 542014839: Node.js 12 is not supported.

## 3.1.0

### Minor Changes

- 724c5abd8: support "publishConfig.directory" field

## 3.0.0

### Major Changes

- 97b986fbc: Node.js 10 support is dropped. At least Node.js 12.17 is required for the package to work.

## 2.0.3

### Patch Changes

- a2ef8084f: Use the same versions of dependencies across the pnpm monorepo.

## 2.0.2

### Patch Changes

- c56438567: Update cross-spawn to ^7.0.3

## 2.0.2
