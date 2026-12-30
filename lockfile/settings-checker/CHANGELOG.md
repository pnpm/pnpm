# @pnpm/lockfile.settings-checker

## 1001.1.6

### Patch Changes

- Updated dependencies [0388517]
  - @pnpm/lockfile.verification@1001.2.30
  - @pnpm/crypto.hash@1000.2.2

## 1001.1.5

### Patch Changes

- @pnpm/lockfile.verification@1001.2.29
- @pnpm/crypto.hash@1000.2.2

## 1001.1.4

### Patch Changes

- @pnpm/lockfile.verification@1001.2.28

## 1001.1.3

### Patch Changes

- @pnpm/lockfile.types@1002.1.2
- @pnpm/lockfile.verification@1001.2.27
- @pnpm/crypto.hash@1000.2.2

## 1001.1.2

### Patch Changes

- @pnpm/lockfile.verification@1001.2.26

## 1001.1.1

### Patch Changes

- Updated dependencies [edbe2a7]
  - @pnpm/lockfile.types@1002.1.1
  - @pnpm/lockfile.verification@1001.2.25
  - @pnpm/crypto.hash@1000.2.2

## 1001.1.0

### Minor Changes

- 28204a4: Added a new `dedupePeers` setting that reduces peer dependency duplication. When enabled, peer dependency suffixes use version-only identifiers (`name@version`) instead of full dep paths, eliminating nested suffixes like `(foo@1.0.0(bar@2.0.0))`. This dramatically reduces the number of package instances in projects with many recursive peer dependencies [#11070](https://github.com/pnpm/pnpm/issues/11070).

### Patch Changes

- Updated dependencies [28204a4]
  - @pnpm/lockfile.types@1002.1.0
  - @pnpm/lockfile.verification@1001.2.24
  - @pnpm/parse-overrides@1001.0.4
  - @pnpm/crypto.hash@1000.2.2

## 1001.0.30

### Patch Changes

- Updated dependencies [ca2c5f3]
  - @pnpm/lockfile.verification@1001.2.23

## 1001.0.29

### Patch Changes

- @pnpm/lockfile.verification@1001.2.22

## 1001.0.28

### Patch Changes

- @pnpm/crypto.hash@1000.2.2
- @pnpm/lockfile.verification@1001.2.21

## 1001.0.27

### Patch Changes

- @pnpm/lockfile.verification@1001.2.20
- @pnpm/crypto.hash@1000.2.1

## 1001.0.26

### Patch Changes

- @pnpm/lockfile.verification@1001.2.19
- @pnpm/crypto.hash@1000.2.1

## 1001.0.25

### Patch Changes

- @pnpm/lockfile.types@1002.0.9
- @pnpm/lockfile.verification@1001.2.18
- @pnpm/crypto.hash@1000.2.1

## 1001.0.24

### Patch Changes

- @pnpm/lockfile.verification@1001.2.17

## 1001.0.23

### Patch Changes

- @pnpm/lockfile.types@1002.0.8
- @pnpm/lockfile.verification@1001.2.16
- @pnpm/crypto.hash@1000.2.1

## 1001.0.22

### Patch Changes

- @pnpm/lockfile.types@1002.0.7
- @pnpm/lockfile.verification@1001.2.15
- @pnpm/crypto.hash@1000.2.1

## 1001.0.21

### Patch Changes

- @pnpm/lockfile.types@1002.0.6
- @pnpm/lockfile.verification@1001.2.14
- @pnpm/crypto.hash@1000.2.1

## 1001.0.20

### Patch Changes

- 3631b01: Properly throw a frozen lockfile error when changing catalogs defined in `pnpm-workspace.yaml` and running `pnpm install --frozen-lockfile`. This previously passed silently as reported in [#9369](https://github.com/pnpm/pnpm/issues/9369).
- Updated dependencies [3631b01]
  - @pnpm/lockfile.verification@1001.2.13

## 1001.0.19

### Patch Changes

- @pnpm/lockfile.types@1002.0.5
- @pnpm/crypto.hash@1000.2.1

## 1001.0.18

### Patch Changes

- @pnpm/lockfile.types@1002.0.4
- @pnpm/crypto.hash@1000.2.1

## 1001.0.17

### Patch Changes

- @pnpm/lockfile.types@1002.0.3
- @pnpm/crypto.hash@1000.2.1

## 1001.0.16

### Patch Changes

- @pnpm/lockfile.types@1002.0.2
- @pnpm/crypto.hash@1000.2.1

## 1001.0.15

### Patch Changes

- @pnpm/crypto.hash@1000.2.1

## 1001.0.14

### Patch Changes

- @pnpm/parse-overrides@1001.0.3
- @pnpm/crypto.hash@1000.2.0

## 1001.0.13

### Patch Changes

- @pnpm/lockfile.types@1002.0.1
- @pnpm/crypto.hash@1000.2.0

## 1001.0.12

### Patch Changes

- Updated dependencies [d1edf73]
- Updated dependencies [f91922c]
  - @pnpm/lockfile.types@1002.0.0
  - @pnpm/parse-overrides@1001.0.2
  - @pnpm/crypto.hash@1000.2.0

## 1001.0.11

### Patch Changes

- Updated dependencies [1a07b8f]
  - @pnpm/lockfile.types@1001.1.0
  - @pnpm/crypto.hash@1000.2.0
  - @pnpm/parse-overrides@1001.0.1

## 1001.0.10

### Patch Changes

- Updated dependencies [cf630a8]
  - @pnpm/crypto.hash@1000.2.0

## 1001.0.9

### Patch Changes

- @pnpm/lockfile.types@1001.0.8
- @pnpm/crypto.hash@1000.1.1

## 1001.0.8

### Patch Changes

- Updated dependencies [8a9f3a4]
  - @pnpm/parse-overrides@1001.0.0
  - @pnpm/lockfile.types@1001.0.7
  - @pnpm/crypto.hash@1000.1.1

## 1001.0.7

### Patch Changes

- @pnpm/lockfile.types@1001.0.6
- @pnpm/crypto.hash@1000.1.1

## 1001.0.6

### Patch Changes

- @pnpm/lockfile.types@1001.0.5
- @pnpm/crypto.hash@1000.1.1

## 1001.0.5

### Patch Changes

- @pnpm/crypto.hash@1000.1.1

## 1001.0.4

### Patch Changes

- Updated dependencies [daf47e9]
  - @pnpm/crypto.hash@1000.1.0
  - @pnpm/lockfile.types@1001.0.4

## 1001.0.3

### Patch Changes

- @pnpm/lockfile.types@1001.0.3
- @pnpm/crypto.hash@1000.0.0

## 1001.0.2

### Patch Changes

- @pnpm/lockfile.types@1001.0.2
- @pnpm/parse-overrides@1000.0.2
- @pnpm/crypto.hash@1000.0.0

## 1001.0.1

### Patch Changes

- @pnpm/lockfile.types@1001.0.1
- @pnpm/crypto.hash@1000.0.0

## 1001.0.0

### Major Changes

- a76da0c: Removed lockfile conversion from v6 to v9. If you need to convert lockfile v6 to v9, use pnpm CLI v9.

### Minor Changes

- 6483b64: A new setting, `inject-workspace-packages`, has been added to allow hard-linking all local workspace dependencies instead of symlinking them. Previously, this behavior was achievable via the [`dependenciesMeta[].injected`](https://pnpm.io/package_json#dependenciesmetainjected) setting, which remains supported [#8836](https://github.com/pnpm/pnpm/pull/8836).

### Patch Changes

- Updated dependencies [6483b64]
- Updated dependencies [a76da0c]
  - @pnpm/lockfile.types@1001.0.0
  - @pnpm/parse-overrides@1000.0.1
  - @pnpm/crypto.hash@1000.0.0

## 1.0.2

### Patch Changes

- Updated dependencies [dcd2917]
  - @pnpm/crypto.hash@1.0.0
  - @pnpm/parse-overrides@5.1.2

## 1.0.1

### Patch Changes

- @pnpm/crypto.base32-hash@3.0.1

## 1.0.0

### Major Changes

- 51f3ba1: Initial Release
