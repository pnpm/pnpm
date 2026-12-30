# @pnpm/lockfile.verification

## 1001.2.30

### Patch Changes

- 0388517: Updated `semver` to 7.8.6 to prevent excessive CPU use when parsing crafted version ranges [CVE-2026-137201](https://github.com/advisories/GHSA-rfgr-cjwv-66j6).
- Updated dependencies [be01823]
- Updated dependencies [0388517]
  - @pnpm/dependency-path@1001.2.0
  - @pnpm/lockfile.utils@1004.0.7
  - @pnpm/get-context@1001.2.14
  - @pnpm/crypto.hash@1000.2.2

## 1001.2.29

### Patch Changes

- @pnpm/get-context@1001.2.13
- @pnpm/crypto.hash@1000.2.2

## 1001.2.28

### Patch Changes

- @pnpm/get-context@1001.2.12

## 1001.2.27

### Patch Changes

- Updated dependencies [14bceb1]
  - @pnpm/types@1001.3.1
  - @pnpm/dependency-path@1001.1.11
  - @pnpm/lockfile.utils@1004.0.6
  - @pnpm/lockfile.types@1002.1.2
  - @pnpm/get-context@1001.2.11
  - @pnpm/read-package-json@1000.1.9
  - @pnpm/resolver-base@1005.4.3
  - @pnpm/crypto.hash@1000.2.2

## 1001.2.26

### Patch Changes

- Updated dependencies [b8196b8]
  - @pnpm/lockfile.utils@1004.0.5
  - @pnpm/get-context@1001.2.10

## 1001.2.25

### Patch Changes

- Updated dependencies [edbe2a7]
  - @pnpm/lockfile.types@1002.1.1
  - @pnpm/lockfile.utils@1004.0.4
  - @pnpm/resolver-base@1005.4.2
  - @pnpm/get-context@1001.2.9
  - @pnpm/crypto.hash@1000.2.2

## 1001.2.24

### Patch Changes

- Updated dependencies [d89edd0]
- Updated dependencies [28204a4]
  - @pnpm/get-context@1001.2.8
  - @pnpm/lockfile.types@1002.1.0
  - @pnpm/lockfile.utils@1004.0.3
  - @pnpm/read-package-json@1000.1.8
  - @pnpm/crypto.hash@1000.2.2

## 1001.2.23

### Patch Changes

- ca2c5f3: Fix headless install not being used when a project has an injected self-referencing `file:` dependency that resolves to `link:` in the lockfile.
  - @pnpm/get-context@1001.2.7

## 1001.2.22

### Patch Changes

- @pnpm/get-context@1001.2.6

## 1001.2.21

### Patch Changes

- @pnpm/crypto.hash@1000.2.2
- @pnpm/dependency-path@1001.1.10
- @pnpm/get-context@1001.2.5
- @pnpm/lockfile.utils@1004.0.2

## 1001.2.20

### Patch Changes

- @pnpm/get-context@1001.2.4
- @pnpm/crypto.hash@1000.2.1

## 1001.2.19

### Patch Changes

- @pnpm/get-context@1001.2.3
- @pnpm/crypto.hash@1000.2.1

## 1001.2.18

### Patch Changes

- Updated dependencies [d75628a]
  - @pnpm/types@1001.3.0
  - @pnpm/lockfile.types@1002.0.9
  - @pnpm/lockfile.utils@1004.0.1
  - @pnpm/dependency-path@1001.1.9
  - @pnpm/get-context@1001.2.2
  - @pnpm/read-package-json@1000.1.7
  - @pnpm/resolver-base@1005.4.1
  - @pnpm/crypto.hash@1000.2.1

## 1001.2.17

### Patch Changes

- @pnpm/get-context@1001.2.1

## 1001.2.16

### Patch Changes

- Updated dependencies [3f2c5f4]
- Updated dependencies [0958027]
- Updated dependencies [9a2393f]
  - @pnpm/resolver-base@1005.4.0
  - @pnpm/get-context@1001.2.0
  - @pnpm/lockfile.utils@1004.0.0
  - @pnpm/lockfile.types@1002.0.8
  - @pnpm/crypto.hash@1000.2.1

## 1001.2.15

### Patch Changes

- Updated dependencies [59a81aa]
  - @pnpm/types@1001.2.0
  - @pnpm/lockfile.types@1002.0.7
  - @pnpm/lockfile.utils@1003.0.9
  - @pnpm/dependency-path@1001.1.8
  - @pnpm/get-context@1001.1.14
  - @pnpm/read-package-json@1000.1.6
  - @pnpm/resolver-base@1005.3.3
  - @pnpm/crypto.hash@1000.2.1

## 1001.2.14

### Patch Changes

- Updated dependencies [9b05bdd]
  - @pnpm/types@1001.1.0
  - @pnpm/get-context@1001.1.13
  - @pnpm/lockfile.types@1002.0.6
  - @pnpm/lockfile.utils@1003.0.8
  - @pnpm/dependency-path@1001.1.7
  - @pnpm/read-package-json@1000.1.5
  - @pnpm/resolver-base@1005.3.2
  - @pnpm/crypto.hash@1000.2.1

## 1001.2.13

### Patch Changes

- 3631b01: Properly throw a frozen lockfile error when changing catalogs defined in `pnpm-workspace.yaml` and running `pnpm install --frozen-lockfile`. This previously passed silently as reported in [#9369](https://github.com/pnpm/pnpm/issues/9369).
- Updated dependencies [6552272]
  - @pnpm/dependency-path@1001.1.6
  - @pnpm/lockfile.utils@1003.0.7
  - @pnpm/get-context@1001.1.12

## 1001.2.12

### Patch Changes

- Updated dependencies [c206765]
  - @pnpm/types@1001.0.1
  - @pnpm/lockfile.types@1002.0.5
  - @pnpm/lockfile.utils@1003.0.6
  - @pnpm/dependency-path@1001.1.5
  - @pnpm/get-context@1001.1.11
  - @pnpm/read-package-json@1000.1.4
  - @pnpm/resolver-base@1005.3.1
  - @pnpm/crypto.hash@1000.2.1

## 1001.2.11

### Patch Changes

- Updated dependencies [93d4954]
  - @pnpm/resolver-base@1005.3.0
  - @pnpm/lockfile.types@1002.0.4
  - @pnpm/lockfile.utils@1003.0.5
  - @pnpm/get-context@1001.1.10
  - @pnpm/crypto.hash@1000.2.1

## 1001.2.10

### Patch Changes

- Updated dependencies [5847af4]
- Updated dependencies [68ad086]
- Updated dependencies [5847af4]
  - @pnpm/types@1001.0.0
  - @pnpm/resolver-base@1005.2.0
  - @pnpm/lockfile.types@1002.0.3
  - @pnpm/lockfile.utils@1003.0.4
  - @pnpm/dependency-path@1001.1.4
  - @pnpm/get-context@1001.1.9
  - @pnpm/read-package-json@1000.1.3
  - @pnpm/crypto.hash@1000.2.1

## 1001.2.9

### Patch Changes

- Updated dependencies [7c1382f]
- Updated dependencies [7c1382f]
- Updated dependencies [dee39ec]
  - @pnpm/types@1000.9.0
  - @pnpm/resolver-base@1005.1.0
  - @pnpm/lockfile.types@1002.0.2
  - @pnpm/lockfile.utils@1003.0.3
  - @pnpm/dependency-path@1001.1.3
  - @pnpm/get-context@1001.1.8
  - @pnpm/read-package-json@1000.1.2
  - @pnpm/crypto.hash@1000.2.1

## 1001.2.8

### Patch Changes

- @pnpm/crypto.hash@1000.2.1
- @pnpm/dependency-path@1001.1.2
- @pnpm/lockfile.utils@1003.0.2
- @pnpm/get-context@1001.1.7

## 1001.2.7

### Patch Changes

- @pnpm/get-context@1001.1.6
- @pnpm/read-package-json@1000.1.1
- @pnpm/crypto.hash@1000.2.0

## 1001.2.6

### Patch Changes

- Updated dependencies [e792927]
- Updated dependencies [e792927]
  - @pnpm/read-package-json@1000.1.0
  - @pnpm/types@1000.8.0
  - @pnpm/lockfile.types@1002.0.1
  - @pnpm/lockfile.utils@1003.0.1
  - @pnpm/dependency-path@1001.1.1
  - @pnpm/get-context@1001.1.5
  - @pnpm/resolver-base@1005.0.1
  - @pnpm/crypto.hash@1000.2.0

## 1001.2.5

### Patch Changes

- eac7bab: satisfiesPackageManifest also checks if the version in the importer satisfied the range in the `package.json`.

## 1001.2.4

### Patch Changes

- 19b1880: Fix a bug causing `pnpm install` to incorrectly assume the lockfile is up to date after changing a local tarball that has peers dependencies.
- Updated dependencies [d1edf73]
- Updated dependencies [d1edf73]
- Updated dependencies [86b33e9]
- Updated dependencies [d1edf73]
- Updated dependencies [adb097c]
- Updated dependencies [f91922c]
  - @pnpm/dependency-path@1001.1.0
  - @pnpm/lockfile.types@1002.0.0
  - @pnpm/lockfile.utils@1003.0.0
  - @pnpm/resolver-base@1005.0.0
  - @pnpm/read-package-json@1000.0.11
  - @pnpm/get-context@1001.1.4
  - @pnpm/crypto.hash@1000.2.0

## 1001.2.3

### Patch Changes

- Updated dependencies [1a07b8f]
- Updated dependencies [2e85f29]
- Updated dependencies [1a07b8f]
  - @pnpm/types@1000.7.0
  - @pnpm/lockfile.utils@1002.1.0
  - @pnpm/resolver-base@1004.1.0
  - @pnpm/lockfile.types@1001.1.0
  - @pnpm/dependency-path@1001.0.2
  - @pnpm/get-context@1001.1.3
  - @pnpm/read-package-json@1000.0.10
  - @pnpm/crypto.hash@1000.2.0

## 1001.2.2

### Patch Changes

- Updated dependencies [cf630a8]
  - @pnpm/crypto.hash@1000.2.0
  - @pnpm/dependency-path@1001.0.1
  - @pnpm/lockfile.utils@1002.0.1
  - @pnpm/get-context@1001.1.2

## 1001.2.1

### Patch Changes

- Updated dependencies [540986f]
  - @pnpm/dependency-path@1001.0.0
  - @pnpm/lockfile.utils@1002.0.0
  - @pnpm/get-context@1001.1.1

## 1001.2.0

### Minor Changes

- 86e0016: Improve the way the error message displays mismatched specifiers. Show differences instead of 2 whole objects [#9598](https://github.com/pnpm/pnpm/pull/9598).

### Patch Changes

- Updated dependencies [2721291]
- Updated dependencies [6acf819]
- Updated dependencies [b217bbb]
- Updated dependencies [b0ead51]
  - @pnpm/resolver-base@1004.0.0
  - @pnpm/get-context@1001.1.0
  - @pnpm/lockfile.utils@1001.0.12
  - @pnpm/crypto.hash@1000.1.1

## 1001.1.7

### Patch Changes

- 09cf46f: Update `@pnpm/logger` in peer dependencies.
- Updated dependencies [09cf46f]
- Updated dependencies [5ec7255]
  - @pnpm/get-context@1001.0.14
  - @pnpm/types@1000.6.0
  - @pnpm/lockfile.types@1001.0.8
  - @pnpm/lockfile.utils@1001.0.11
  - @pnpm/dependency-path@1000.0.9
  - @pnpm/read-package-json@1000.0.9
  - @pnpm/resolver-base@1003.0.1
  - @pnpm/crypto.hash@1000.1.1

## 1001.1.6

### Patch Changes

- Updated dependencies [8a9f3a4]
- Updated dependencies [5b73df1]
- Updated dependencies [9c3dd03]
- Updated dependencies [5b73df1]
  - @pnpm/resolver-base@1003.0.0
  - @pnpm/logger@1001.0.0
  - @pnpm/types@1000.5.0
  - @pnpm/lockfile.utils@1001.0.10
  - @pnpm/get-context@1001.0.13
  - @pnpm/lockfile.types@1001.0.7
  - @pnpm/dependency-path@1000.0.8
  - @pnpm/read-package-json@1000.0.8
  - @pnpm/crypto.hash@1000.1.1

## 1001.1.5

### Patch Changes

- Updated dependencies [81f441c]
  - @pnpm/resolver-base@1002.0.0
  - @pnpm/lockfile.utils@1001.0.9
  - @pnpm/get-context@1001.0.12
  - @pnpm/crypto.hash@1000.1.1

## 1001.1.4

### Patch Changes

- Updated dependencies [750ae7d]
- Updated dependencies [72cff38]
  - @pnpm/types@1000.4.0
  - @pnpm/resolver-base@1001.0.0
  - @pnpm/lockfile.types@1001.0.6
  - @pnpm/lockfile.utils@1001.0.8
  - @pnpm/dependency-path@1000.0.7
  - @pnpm/get-context@1001.0.11
  - @pnpm/read-package-json@1000.0.7
  - @pnpm/crypto.hash@1000.1.1

## 1001.1.3

### Patch Changes

- Updated dependencies [5f7be64]
- Updated dependencies [5f7be64]
  - @pnpm/types@1000.3.0
  - @pnpm/lockfile.types@1001.0.5
  - @pnpm/lockfile.utils@1001.0.7
  - @pnpm/dependency-path@1000.0.6
  - @pnpm/get-context@1001.0.10
  - @pnpm/read-package-json@1000.0.6
  - @pnpm/resolver-base@1000.2.1
  - @pnpm/crypto.hash@1000.1.1

## 1001.1.2

### Patch Changes

- Updated dependencies [3d52365]
  - @pnpm/resolver-base@1000.2.0
  - @pnpm/get-context@1001.0.9
  - @pnpm/lockfile.utils@1001.0.6
  - @pnpm/crypto.hash@1000.1.1

## 1001.1.1

### Patch Changes

- @pnpm/crypto.hash@1000.1.1
- @pnpm/dependency-path@1000.0.5
- @pnpm/lockfile.utils@1001.0.5
- @pnpm/get-context@1001.0.8

## 1001.1.0

### Minor Changes

- daf47e9: Projects using a `file:` dependency on a local tarball file (i.e. `.tgz`, `.tar.gz`, `.tar`) will see a performance improvement during installation. Previously, using a `file:` dependency on a tarball caused the lockfile resolution step to always run. The lockfile will now be considered up-to-date if the tarball is unchanged.

### Patch Changes

- Updated dependencies [daf47e9]
- Updated dependencies [a5e4965]
  - @pnpm/crypto.hash@1000.1.0
  - @pnpm/types@1000.2.1
  - @pnpm/dependency-path@1000.0.4
  - @pnpm/lockfile.types@1001.0.4
  - @pnpm/lockfile.utils@1001.0.4
  - @pnpm/get-context@1001.0.7
  - @pnpm/read-package-json@1000.0.5
  - @pnpm/resolver-base@1000.1.4

## 1001.0.6

### Patch Changes

- Updated dependencies [8fcc221]
  - @pnpm/types@1000.2.0
  - @pnpm/lockfile.types@1001.0.3
  - @pnpm/lockfile.utils@1001.0.3
  - @pnpm/dependency-path@1000.0.3
  - @pnpm/get-context@1001.0.6
  - @pnpm/read-package-json@1000.0.4
  - @pnpm/resolver-base@1000.1.3

## 1001.0.5

### Patch Changes

- @pnpm/get-context@1001.0.5

## 1001.0.4

### Patch Changes

- Updated dependencies [b562deb]
  - @pnpm/types@1000.1.1
  - @pnpm/get-context@1001.0.4
  - @pnpm/lockfile.types@1001.0.2
  - @pnpm/lockfile.utils@1001.0.2
  - @pnpm/dependency-path@1000.0.2
  - @pnpm/read-package-json@1000.0.3
  - @pnpm/resolver-base@1000.1.2

## 1001.0.3

### Patch Changes

- Updated dependencies [9591a18]
  - @pnpm/types@1000.1.0
  - @pnpm/lockfile.types@1001.0.1
  - @pnpm/lockfile.utils@1001.0.1
  - @pnpm/dependency-path@1000.0.1
  - @pnpm/get-context@1001.0.3
  - @pnpm/read-package-json@1000.0.2
  - @pnpm/resolver-base@1000.1.1

## 1001.0.2

### Patch Changes

- @pnpm/get-context@1001.0.2

## 1001.0.1

### Patch Changes

- @pnpm/get-context@1001.0.1

## 1001.0.0

### Major Changes

- a76da0c: Removed lockfile conversion from v6 to v9. If you need to convert lockfile v6 to v9, use pnpm CLI v9.

### Patch Changes

- Updated dependencies [6483b64]
- Updated dependencies [a76da0c]
  - @pnpm/resolver-base@1000.1.0
  - @pnpm/lockfile.types@1001.0.0
  - @pnpm/get-context@1001.0.0
  - @pnpm/lockfile.utils@1001.0.0
  - @pnpm/read-package-json@1000.0.1

## 1.1.0

### Minor Changes

- 19d5b51: Export `linkedPackagesAreUpToDate` and `getWorkspacePackagesByDirectory`

### Patch Changes

- Updated dependencies [dcd2917]
- Updated dependencies [9ea8fa4]
- Updated dependencies [9ea8fa4]
- Updated dependencies [9ea8fa4]
- Updated dependencies [9ea8fa4]
- Updated dependencies [9ea8fa4]
- Updated dependencies [d55b259]
  - @pnpm/dependency-path@6.0.0
  - @pnpm/get-context@13.0.0
  - @pnpm/lockfile.utils@1.0.5
  - @pnpm/read-package-json@9.0.10

## 1.0.6

### Patch Changes

- Updated dependencies [f9a095c]
  - @pnpm/get-context@12.0.7
  - @pnpm/dependency-path@5.1.7
  - @pnpm/lockfile.utils@1.0.4

## 1.0.5

### Patch Changes

- @pnpm/get-context@12.0.6
- @pnpm/read-package-json@9.0.9

## 1.0.4

### Patch Changes

- Updated dependencies [d500d9f]
  - @pnpm/types@12.2.0
  - @pnpm/lockfile.types@1.0.3
  - @pnpm/lockfile.utils@1.0.3
  - @pnpm/dependency-path@5.1.6
  - @pnpm/get-context@12.0.5
  - @pnpm/read-package-json@9.0.8
  - @pnpm/resolver-base@13.0.4

## 1.0.3

### Patch Changes

- Updated dependencies [7ee59a1]
  - @pnpm/types@12.1.0
  - @pnpm/lockfile.types@1.0.2
  - @pnpm/lockfile.utils@1.0.2
  - @pnpm/dependency-path@5.1.5
  - @pnpm/get-context@12.0.4
  - @pnpm/read-package-json@9.0.7
  - @pnpm/resolver-base@13.0.3

## 1.0.2

### Patch Changes

- dc902fd: Don't crash when the lockfile doesn't have a project in it during verification.

## 1.0.1

### Patch Changes

- Updated dependencies [cb006df]
  - @pnpm/lockfile.types@1.0.1
  - @pnpm/types@12.0.0
  - @pnpm/lockfile.utils@1.0.1
  - @pnpm/dependency-path@5.1.4
  - @pnpm/get-context@12.0.3
  - @pnpm/read-package-json@9.0.6
  - @pnpm/resolver-base@13.0.2

## 1.0.0

### Major Changes

- 2e3eae3: Initial release.

### Patch Changes

- Updated dependencies [c5ef9b0]
- Updated dependencies [797ef0f]
  - @pnpm/lockfile.utils@1.0.0
  - @pnpm/lockfile.types@1.0.0
  - @pnpm/get-context@12.0.2
