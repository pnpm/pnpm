# @pnpm/config.deps-installer

## 1000.1.12

### Patch Changes

- 0388517: Updated `semver` to 7.8.6 to prevent excessive CPU use when parsing crafted version ranges [CVE-2026-137201](https://github.com/advisories/GHSA-rfgr-cjwv-66j6).
- Updated dependencies [0388517]
  - @pnpm/npm-resolver@1005.2.7
  - @pnpm/package-store@1007.1.11
  - @pnpm/config.config-writer@1000.1.6

## 1000.1.11

### Patch Changes

- @pnpm/package-store@1007.1.10

## 1000.1.10

### Patch Changes

- @pnpm/package-store@1007.1.9

## 1000.1.9

### Patch Changes

- 352ae48: Security: validate config dependency names and versions before using them to build filesystem paths. A `pnpm-workspace.yaml` with a traversal-shaped `configDependencies` name (such as `../../PWNED`) or version (such as `../../../PWNED`) could previously cause `pnpm install` to create symlinks or write package files outside `node_modules/.pnpm-config` and the store. Names must now be valid npm package names and versions must be exact semver versions. See [GHSA-qrv3-253h-g69c](https://github.com/pnpm/pnpm/security/advisories/GHSA-qrv3-253h-g69c).
  - @pnpm/package-store@1007.1.8

## 1000.1.8

### Patch Changes

- Updated dependencies [14bceb1]
  - @pnpm/types@1001.3.1
  - @pnpm/config.config-writer@1000.1.5
  - @pnpm/pick-registry-for-package@1000.0.17
  - @pnpm/fetch@1001.0.1
  - @pnpm/core-loggers@1001.0.10
  - @pnpm/read-package-json@1000.1.9
  - @pnpm/npm-resolver@1005.2.6
  - @pnpm/package-store@1007.1.8

## 1000.1.7

### Patch Changes

- Updated dependencies [99cdedc]
- Updated dependencies [4a04433]
  - @pnpm/network.auth-header@1001.0.0
  - @pnpm/npm-resolver@1005.2.5
  - @pnpm/package-store@1007.1.7

## 1000.1.6

### Patch Changes

- @pnpm/package-store@1007.1.7
- @pnpm/npm-resolver@1005.2.4
- @pnpm/config.config-writer@1000.1.4

## 1000.1.5

### Patch Changes

- Updated dependencies [523f816]
- Updated dependencies [523f816]
- Updated dependencies [9ab69a5]
  - @pnpm/npm-resolver@1005.2.3
  - @pnpm/error@1000.1.0
  - @pnpm/network.auth-header@1000.0.7
  - @pnpm/read-package-json@1000.1.8
  - @pnpm/package-store@1007.1.6
  - @pnpm/config.config-writer@1000.1.3

## 1000.1.4

### Patch Changes

- Updated dependencies [d15ac84]
- Updated dependencies [1e28c91]
  - @pnpm/npm-resolver@1005.2.2
  - @pnpm/config.config-writer@1000.1.2
  - @pnpm/package-store@1007.1.5

## 1000.1.3

### Patch Changes

- @pnpm/npm-resolver@1005.2.1
- @pnpm/package-store@1007.1.4
- @pnpm/config.config-writer@1000.1.1

## 1000.1.2

### Patch Changes

- Updated dependencies [4471eb8]
- Updated dependencies [ed87c99]
  - @pnpm/config.config-writer@1000.1.0
  - @pnpm/npm-resolver@1005.2.0
  - @pnpm/package-store@1007.1.3

## 1000.1.1

### Patch Changes

- Updated dependencies [a484cea]
- Updated dependencies [a484cea]
  - @pnpm/npm-resolver@1005.1.2
  - @pnpm/fetch@1001.0.0
  - @pnpm/package-store@1007.1.3

## 1000.1.0

### Minor Changes

- d75628a: Fixed installation of config dependencies from private registries.

  Added support for object type in `configDependencies` when the tarball URL returned from package metadata differs from the computed URL [#10431](https://github.com/pnpm/pnpm/pull/10431).

### Patch Changes

- Updated dependencies [d75628a]
- Updated dependencies [80a6080]
  - @pnpm/types@1001.3.0
  - @pnpm/npm-resolver@1005.1.1
  - @pnpm/config.config-writer@1000.0.21
  - @pnpm/pick-registry-for-package@1000.0.16
  - @pnpm/fetch@1000.2.11
  - @pnpm/core-loggers@1001.0.9
  - @pnpm/read-package-json@1000.1.7
  - @pnpm/package-store@1007.1.2

## 1000.0.28

### Patch Changes

- Updated dependencies [7e08794]
  - @pnpm/package-store@1007.1.1

## 1000.0.27

### Patch Changes

- Updated dependencies [3f2c5f4]
- Updated dependencies [0958027]
- Updated dependencies [0958027]
  - @pnpm/npm-resolver@1005.1.0
  - @pnpm/package-store@1007.1.0
  - @pnpm/config.config-writer@1000.0.20

## 1000.0.26

### Patch Changes

- Updated dependencies [71624c9]
- Updated dependencies [080857a]
  - @pnpm/npm-resolver@1005.0.2
  - @pnpm/package-store@1007.0.0

## 1000.0.25

### Patch Changes

- Updated dependencies [59a81aa]
- Updated dependencies [cfec937]
  - @pnpm/types@1001.2.0
  - @pnpm/npm-resolver@1005.0.1
  - @pnpm/config.config-writer@1000.0.19
  - @pnpm/pick-registry-for-package@1000.0.15
  - @pnpm/fetch@1000.2.10
  - @pnpm/core-loggers@1001.0.8
  - @pnpm/read-package-json@1000.1.6
  - @pnpm/package-store@1006.0.0

## 1000.0.24

### Patch Changes

- Updated dependencies [17d34fa]
- Updated dependencies [17d34fa]
- Updated dependencies [8e05103]
- Updated dependencies [9b05bdd]
  - @pnpm/npm-resolver@1005.0.0
  - @pnpm/types@1001.1.0
  - @pnpm/config.config-writer@1000.0.18
  - @pnpm/pick-registry-for-package@1000.0.14
  - @pnpm/fetch@1000.2.9
  - @pnpm/core-loggers@1001.0.7
  - @pnpm/read-package-json@1000.1.5
  - @pnpm/package-store@1005.0.1

## 1000.0.23

### Patch Changes

- Updated dependencies [2c0cbe7]
- Updated dependencies [287712d]
  - @pnpm/npm-resolver@1004.6.2
  - @pnpm/package-store@1005.0.0

## 1000.0.22

### Patch Changes

- Updated dependencies [c206765]
- Updated dependencies [32dae02]
  - @pnpm/types@1001.0.1
  - @pnpm/package-store@1004.0.3
  - @pnpm/config.config-writer@1000.0.17
  - @pnpm/pick-registry-for-package@1000.0.13
  - @pnpm/fetch@1000.2.8
  - @pnpm/core-loggers@1001.0.6
  - @pnpm/read-package-json@1000.1.4
  - @pnpm/npm-resolver@1004.6.1

## 1000.0.21

### Patch Changes

- Updated dependencies [2b81704]
- Updated dependencies [93d4954]
  - @pnpm/npm-resolver@1004.6.0
  - @pnpm/package-store@1004.0.2
  - @pnpm/config.config-writer@1000.0.16

## 1000.0.20

### Patch Changes

- Updated dependencies [5847af4]
- Updated dependencies [68ad086]
- Updated dependencies [5847af4]
  - @pnpm/types@1001.0.0
  - @pnpm/npm-resolver@1004.5.0
  - @pnpm/config.config-writer@1000.0.15
  - @pnpm/pick-registry-for-package@1000.0.12
  - @pnpm/fetch@1000.2.7
  - @pnpm/core-loggers@1001.0.5
  - @pnpm/read-package-json@1000.1.3
  - @pnpm/package-store@1004.0.1

## 1000.0.19

### Patch Changes

- Updated dependencies [6c3dcb8]
  - @pnpm/npm-resolver@1004.4.1
  - @pnpm/package-store@1004.0.0

## 1000.0.18

### Patch Changes

- Updated dependencies [7c1382f]
- Updated dependencies [7c1382f]
- Updated dependencies [dee39ec]
  - @pnpm/types@1000.9.0
  - @pnpm/npm-resolver@1004.4.0
  - @pnpm/package-store@1004.0.0
  - @pnpm/config.config-writer@1000.0.14
  - @pnpm/pick-registry-for-package@1000.0.11
  - @pnpm/fetch@1000.2.6
  - @pnpm/core-loggers@1001.0.4
  - @pnpm/read-package-json@1000.1.2

## 1000.0.17

### Patch Changes

- @pnpm/package-store@1003.0.0

## 1000.0.16

### Patch Changes

- Updated dependencies [fb4da0c]
  - @pnpm/npm-resolver@1004.3.0
  - @pnpm/package-store@1002.0.12
  - @pnpm/config.config-writer@1000.0.13

## 1000.0.15

### Patch Changes

- Updated dependencies [baf8bf6]
- Updated dependencies [702ddb9]
  - @pnpm/npm-resolver@1004.2.3
  - @pnpm/package-store@1002.0.11

## 1000.0.14

### Patch Changes

- Updated dependencies [121b44e]
- Updated dependencies [02f8b69]
  - @pnpm/npm-resolver@1004.2.2
  - @pnpm/package-store@1002.0.11

## 1000.0.13

### Patch Changes

- @pnpm/error@1000.0.5
- @pnpm/npm-resolver@1004.2.1
- @pnpm/network.auth-header@1000.0.6
- @pnpm/read-package-json@1000.1.1
- @pnpm/config.config-writer@1000.0.12
- @pnpm/package-store@1002.0.11

## 1000.0.12

### Patch Changes

- Updated dependencies [e792927]
- Updated dependencies [38e2599]
- Updated dependencies [e792927]
  - @pnpm/read-package-json@1000.1.0
  - @pnpm/npm-resolver@1004.2.0
  - @pnpm/types@1000.8.0
  - @pnpm/config.config-writer@1000.0.11
  - @pnpm/pick-registry-for-package@1000.0.10
  - @pnpm/fetch@1000.2.5
  - @pnpm/core-loggers@1001.0.3
  - @pnpm/package-store@1002.0.10

## 1000.0.11

### Patch Changes

- Updated dependencies [87d3aa8]
  - @pnpm/fetch@1000.2.4
  - @pnpm/config.config-writer@1000.0.10
  - @pnpm/npm-resolver@1004.1.3
  - @pnpm/package-store@1002.0.9

## 1000.0.10

### Patch Changes

- Updated dependencies [adb097c]
  - @pnpm/read-package-json@1000.0.11
  - @pnpm/error@1000.0.4
  - @pnpm/npm-resolver@1004.1.3
  - @pnpm/config.config-writer@1000.0.9
  - @pnpm/package-store@1002.0.9
  - @pnpm/network.auth-header@1000.0.5

## 1000.0.9

### Patch Changes

- Updated dependencies [1a07b8f]
  - @pnpm/types@1000.7.0
  - @pnpm/config.config-writer@1000.0.8
  - @pnpm/pick-registry-for-package@1000.0.9
  - @pnpm/fetch@1000.2.3
  - @pnpm/core-loggers@1001.0.2
  - @pnpm/read-package-json@1000.0.10
  - @pnpm/npm-resolver@1004.1.2
  - @pnpm/package-store@1002.0.8
  - @pnpm/error@1000.0.3
  - @pnpm/network.auth-header@1000.0.4

## 1000.0.8

### Patch Changes

- @pnpm/config.config-writer@1000.0.7
- @pnpm/npm-resolver@1004.1.1
- @pnpm/package-store@1002.0.7

## 1000.0.7

### Patch Changes

- @pnpm/package-store@1002.0.6

## 1000.0.6

### Patch Changes

- Updated dependencies [2721291]
  - @pnpm/npm-resolver@1004.1.0
  - @pnpm/package-store@1002.0.5
  - @pnpm/config.config-writer@1000.0.6

## 1000.0.5

### Patch Changes

- @pnpm/package-store@1002.0.4

## 1000.0.4

### Patch Changes

- 09cf46f: Update `@pnpm/logger` in peer dependencies.
- Updated dependencies [51bd373]
- Updated dependencies [09cf46f]
- Updated dependencies [5ec7255]
  - @pnpm/network.auth-header@1000.0.3
  - @pnpm/npm-resolver@1004.0.1
  - @pnpm/core-loggers@1001.0.1
  - @pnpm/package-store@1002.0.3
  - @pnpm/fetch@1000.2.2
  - @pnpm/types@1000.6.0
  - @pnpm/config.config-writer@1000.0.5
  - @pnpm/pick-registry-for-package@1000.0.8
  - @pnpm/read-package-json@1000.0.9

## 1000.0.3

### Patch Changes

- @pnpm/config.config-writer@1000.0.4
- @pnpm/package-store@1002.0.2

## 1000.0.2

### Patch Changes

- Updated dependencies [8a9f3a4]
- Updated dependencies [5b73df1]
- Updated dependencies [9c3dd03]
- Updated dependencies [5b73df1]
  - @pnpm/parse-wanted-dependency@1001.0.0
  - @pnpm/npm-resolver@1004.0.0
  - @pnpm/core-loggers@1001.0.0
  - @pnpm/logger@1001.0.0
  - @pnpm/types@1000.5.0
  - @pnpm/package-store@1002.0.2
  - @pnpm/fetch@1000.2.1
  - @pnpm/config.config-writer@1000.0.3
  - @pnpm/pick-registry-for-package@1000.0.7
  - @pnpm/read-package-json@1000.0.8

## 1000.0.1

### Patch Changes

- Updated dependencies [81f441c]
- Updated dependencies [17b7e9f]
  - @pnpm/npm-resolver@1003.0.0
  - @pnpm/config.config-writer@1000.0.2
  - @pnpm/package-store@1002.0.1

## 1000.0.0

### Major Changes

- 1413c25: Initial release.

### Minor Changes

- 750ae7d: Now you can use the `pnpm add` command with the `--config` flag to install new configurational dependencies [#9377](https://github.com/pnpm/pnpm/pull/9377).

### Patch Changes

- Updated dependencies [750ae7d]
- Updated dependencies [72cff38]
- Updated dependencies [750ae7d]
- Updated dependencies [750ae7d]
  - @pnpm/types@1000.4.0
  - @pnpm/npm-resolver@1002.0.0
  - @pnpm/package-store@1002.0.0
  - @pnpm/core-loggers@1000.2.0
  - @pnpm/fetch@1000.2.0
  - @pnpm/config.config-writer@1000.0.1
  - @pnpm/pick-registry-for-package@1000.0.6
  - @pnpm/read-package-json@1000.0.7
