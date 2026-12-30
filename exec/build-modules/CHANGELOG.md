# @pnpm/build-modules

## 1007.0.21

### Patch Changes

- Updated dependencies [be01823]
- Updated dependencies [76ad9e4]
- Updated dependencies [0388517]
  - @pnpm/dependency-path@1001.2.0
  - @pnpm/config@1004.11.9
  - @pnpm/link-bins@1000.3.10
  - @pnpm/calc-dep-state@1003.0.8
  - @pnpm/lifecycle@1001.0.40
  - @pnpm/worker@1000.6.13
  - @pnpm/fs.hard-link-dir@1000.0.6
  - @pnpm/patching.apply-patch@1000.0.9

## 1007.0.20

### Patch Changes

- Updated dependencies [d5933c6]
  - @pnpm/config@1004.11.8
  - @pnpm/worker@1000.6.12
  - @pnpm/lifecycle@1001.0.39
  - @pnpm/fs.hard-link-dir@1000.0.6
  - @pnpm/patching.apply-patch@1000.0.9

## 1007.0.19

### Patch Changes

- Updated dependencies [e7888e5]
  - @pnpm/config@1004.11.7

## 1007.0.18

### Patch Changes

- Updated dependencies [78e29fe]
- Updated dependencies [36928be]
  - @pnpm/calc-dep-state@1003.0.7
  - @pnpm/config@1004.11.6

## 1007.0.17

### Patch Changes

- Updated dependencies [217fbe0]
  - @pnpm/config@1004.11.5
  - @pnpm/worker@1000.6.11

## 1007.0.16

### Patch Changes

- Updated dependencies [598ea3f]
- Updated dependencies [f85557b]
  - @pnpm/config@1004.11.4

## 1007.0.15

### Patch Changes

- 14bceb1: Require trusted package identity before package-name `onlyBuiltDependencies` (and `allowBuilds`) entries can approve lifecycle scripts for git, git-hosted tarball, direct tarball, and local directory artifacts. To approve one of those artifacts explicitly, use its peer-suffix-free lockfile depPath as the key. Lockfile entries are now rejected when a registry-style dependency path (`name@semver`) is backed by a git, directory, or git-hosted tarball resolution (`ERR_PNPM_RESOLUTION_SHAPE_MISMATCH`), so the dependency path is a reliable artifact identity by the time scripts can run.
- Updated dependencies [c452019]
- Updated dependencies [c452019]
- Updated dependencies [14bceb1]
  - @pnpm/config@1004.11.3
  - @pnpm/types@1001.3.1
  - @pnpm/dependency-path@1001.1.11
  - @pnpm/link-bins@1000.3.9
  - @pnpm/lifecycle@1001.0.39
  - @pnpm/calc-dep-state@1003.0.6
  - @pnpm/core-loggers@1001.0.10
  - @pnpm/read-package-json@1000.1.9
  - @pnpm/store-controller-types@1004.5.3
  - @pnpm/worker@1000.6.10
  - @pnpm/fs.hard-link-dir@1000.0.6
  - @pnpm/patching.apply-patch@1000.0.9

## 1007.0.14

### Patch Changes

- @pnpm/calc-dep-state@1003.0.5

## 1007.0.13

### Patch Changes

- Updated dependencies [99cdedc]
- Updated dependencies [6c0f294]
- Updated dependencies [6481f6c]
  - @pnpm/config@1004.11.2
  - @pnpm/worker@1000.6.9
  - @pnpm/patching.apply-patch@1000.0.9

## 1007.0.12

### Patch Changes

- @pnpm/calc-dep-state@1003.0.4
- @pnpm/store-controller-types@1004.5.2
- @pnpm/config@1004.11.1
- @pnpm/lifecycle@1001.0.38
- @pnpm/fs.hard-link-dir@1000.0.6
- @pnpm/patching.apply-patch@1000.0.8
- @pnpm/worker@1000.6.8

## 1007.0.11

### Patch Changes

- Updated dependencies [28204a4]
- Updated dependencies [cb17c44]
  - @pnpm/config@1004.11.0
  - @pnpm/link-bins@1000.3.8
  - @pnpm/calc-dep-state@1003.0.3
  - @pnpm/lifecycle@1001.0.37
  - @pnpm/patching.apply-patch@1000.0.8
  - @pnpm/read-package-json@1000.1.8
  - @pnpm/worker@1000.6.7
  - @pnpm/fs.hard-link-dir@1000.0.6

## 1007.0.10

### Patch Changes

- Updated dependencies [5163697]
  - @pnpm/config@1004.10.4

## 1007.0.9

### Patch Changes

- Updated dependencies [6eedf82]
  - @pnpm/config@1004.10.3
  - @pnpm/worker@1000.6.6

## 1007.0.8

### Patch Changes

- Updated dependencies [dac1177]
  - @pnpm/link-bins@1000.3.7
  - @pnpm/lifecycle@1001.0.36

## 1007.0.7

### Patch Changes

- @pnpm/fs.hard-link-dir@1000.0.6
- @pnpm/worker@1000.6.5
- @pnpm/dependency-path@1001.1.10
- @pnpm/config@1004.10.2
- @pnpm/link-bins@1000.3.6
- @pnpm/calc-dep-state@1003.0.2
- @pnpm/lifecycle@1001.0.35
- @pnpm/patching.apply-patch@1000.0.7

## 1007.0.6

### Patch Changes

- Updated dependencies [595cd41]
  - @pnpm/config@1004.10.1

## 1007.0.5

### Patch Changes

- Updated dependencies [7d8be9f]
- Updated dependencies [b2347e7]
- Updated dependencies [7f18264]
- Updated dependencies [a57ba4e]
  - @pnpm/config@1004.10.0
  - @pnpm/worker@1000.6.4
  - @pnpm/lifecycle@1001.0.34
  - @pnpm/fs.hard-link-dir@1000.0.5
  - @pnpm/patching.apply-patch@1000.0.7

## 1007.0.4

### Patch Changes

- @pnpm/link-bins@1000.3.5
- @pnpm/worker@1000.6.3
- @pnpm/lifecycle@1001.0.34
- @pnpm/config@1004.9.2
- @pnpm/fs.hard-link-dir@1000.0.5
- @pnpm/patching.apply-patch@1000.0.7

## 1007.0.3

### Patch Changes

- Updated dependencies [d75628a]
  - @pnpm/types@1001.3.0
  - @pnpm/config@1004.9.2
  - @pnpm/lifecycle@1001.0.33
  - @pnpm/calc-dep-state@1003.0.1
  - @pnpm/core-loggers@1001.0.9
  - @pnpm/dependency-path@1001.1.9
  - @pnpm/link-bins@1000.3.4
  - @pnpm/read-package-json@1000.1.7
  - @pnpm/store-controller-types@1004.5.1
  - @pnpm/worker@1000.6.2
  - @pnpm/fs.hard-link-dir@1000.0.5
  - @pnpm/patching.apply-patch@1000.0.7

## 1007.0.2

### Patch Changes

- Updated dependencies [f022a1b]
  - @pnpm/config@1004.9.1

## 1007.0.1

### Patch Changes

- Updated dependencies [3f2c5f4]
- Updated dependencies [99e1ada]
- Updated dependencies [afb8a3d]
  - @pnpm/store-controller-types@1004.5.0
  - @pnpm/config@1004.9.0
  - @pnpm/calc-dep-state@1003.0.0
  - @pnpm/lifecycle@1001.0.32
  - @pnpm/worker@1000.6.1
  - @pnpm/fs.hard-link-dir@1000.0.5
  - @pnpm/patching.apply-patch@1000.0.7

## 1007.0.0

### Patch Changes

- Updated dependencies [914f2e5]
  - @pnpm/worker@1000.6.0
  - @pnpm/store-controller-types@1004.4.1
  - @pnpm/calc-dep-state@1002.0.15
  - @pnpm/lifecycle@1001.0.31
  - @pnpm/config@1004.8.1
  - @pnpm/fs.hard-link-dir@1000.0.5
  - @pnpm/patching.apply-patch@1000.0.7

## 1006.0.0

### Patch Changes

- Updated dependencies [73cc635]
- Updated dependencies [59a81aa]
- Updated dependencies [4077539]
- Updated dependencies [b7d3ec6]
  - @pnpm/config@1004.8.0
  - @pnpm/types@1001.2.0
  - @pnpm/store-controller-types@1004.4.0
  - @pnpm/worker@1000.5.0
  - @pnpm/lifecycle@1001.0.30
  - @pnpm/calc-dep-state@1002.0.14
  - @pnpm/core-loggers@1001.0.8
  - @pnpm/dependency-path@1001.1.8
  - @pnpm/link-bins@1000.3.3
  - @pnpm/read-package-json@1000.1.6
  - @pnpm/fs.hard-link-dir@1000.0.5
  - @pnpm/patching.apply-patch@1000.0.7

## 1005.0.0

### Major Changes

- 9b05bdd: `ignoreBuilds` is now a set of DepPath.

### Patch Changes

- Updated dependencies [9b05bdd]
  - @pnpm/types@1001.1.0
  - @pnpm/config@1004.7.1
  - @pnpm/lifecycle@1001.0.29
  - @pnpm/calc-dep-state@1002.0.13
  - @pnpm/core-loggers@1001.0.7
  - @pnpm/dependency-path@1001.1.7
  - @pnpm/link-bins@1000.3.2
  - @pnpm/read-package-json@1000.1.5
  - @pnpm/store-controller-types@1004.3.2
  - @pnpm/worker@1000.4.1
  - @pnpm/fs.hard-link-dir@1000.0.5
  - @pnpm/patching.apply-patch@1000.0.7

## 1004.0.1

### Patch Changes

- 033a256: `pnpm install` should build any dependencies that were added to `onlyBuiltDependencies` and were not built yet [#10256](https://github.com/pnpm/pnpm/pull/10256).
- Updated dependencies [b0ec709]
  - @pnpm/config@1004.7.0

## 1004.0.0

### Patch Changes

- Updated dependencies [d42558f]
- Updated dependencies [66b2c58]
- Updated dependencies [463f30c]
- Updated dependencies [6552272]
- Updated dependencies [615c066]
  - @pnpm/worker@1000.4.0
  - @pnpm/fs.hard-link-dir@1000.0.5
  - @pnpm/calc-dep-state@1002.0.12
  - @pnpm/config@1004.6.2

## 1003.0.2

### Patch Changes

- Updated dependencies [c206765]
  - @pnpm/types@1001.0.1
  - @pnpm/config@1004.6.1
  - @pnpm/link-bins@1000.3.1
  - @pnpm/lifecycle@1001.0.28
  - @pnpm/calc-dep-state@1002.0.11
  - @pnpm/core-loggers@1001.0.6
  - @pnpm/read-package-json@1000.1.4
  - @pnpm/store-controller-types@1004.3.1
  - @pnpm/worker@1000.3.3
  - @pnpm/fs.hard-link-dir@1000.0.4
  - @pnpm/patching.apply-patch@1000.0.7

## 1003.0.1

### Patch Changes

- Updated dependencies [4a9422d]
- Updated dependencies [93d4954]
  - @pnpm/fs.hard-link-dir@1000.0.4
  - @pnpm/store-controller-types@1004.3.0
  - @pnpm/config@1004.6.0
  - @pnpm/worker@1000.3.2
  - @pnpm/lifecycle@1001.0.27
  - @pnpm/calc-dep-state@1002.0.10
  - @pnpm/patching.apply-patch@1000.0.7

## 1003.0.0

### Major Changes

- 5847af4: Replaced fetchingBundledManifest with fetching.

### Patch Changes

- Updated dependencies [5847af4]
- Updated dependencies [7b19077]
- Updated dependencies [68ad086]
- Updated dependencies [a7cf087]
- Updated dependencies [5847af4]
- Updated dependencies [36eb104]
  - @pnpm/types@1001.0.0
  - @pnpm/config@1004.5.0
  - @pnpm/store-controller-types@1004.2.0
  - @pnpm/fs.hard-link-dir@1000.0.3
  - @pnpm/link-bins@1000.3.0
  - @pnpm/lifecycle@1001.0.26
  - @pnpm/calc-dep-state@1002.0.9
  - @pnpm/core-loggers@1001.0.5
  - @pnpm/read-package-json@1000.1.3
  - @pnpm/worker@1000.3.1
  - @pnpm/patching.apply-patch@1000.0.7

## 1002.0.0

### Minor Changes

- dee39ec: You can now allow specific versions of dependencies to run postinstall scripts. `onlyBuiltDependencies` now accepts package names with lists of trusted versions. For example:

  ```yaml
  onlyBuiltDependencies:
    - nx@21.6.4 || 21.6.5
    - esbuild@0.25.1
  ```

  Related PR: [#10104](https://github.com/pnpm/pnpm/pull/10104).

### Patch Changes

- Updated dependencies [8993f68]
- Updated dependencies [7c1382f]
- Updated dependencies [7c1382f]
- Updated dependencies [dee39ec]
  - @pnpm/worker@1000.3.0
  - @pnpm/types@1000.9.0
  - @pnpm/store-controller-types@1004.1.0
  - @pnpm/config@1004.4.2
  - @pnpm/lifecycle@1001.0.25
  - @pnpm/calc-dep-state@1002.0.8
  - @pnpm/core-loggers@1001.0.4
  - @pnpm/link-bins@1000.2.6
  - @pnpm/read-package-json@1000.1.2
  - @pnpm/fs.hard-link-dir@1000.0.2
  - @pnpm/patching.apply-patch@1000.0.7

## 1001.0.1

### Patch Changes

- Updated dependencies [9865167]
- Updated dependencies [a8797c4]
  - @pnpm/config@1004.4.1
  - @pnpm/link-bins@1000.2.5
  - @pnpm/lifecycle@1001.0.24

## 1001.0.0

### Patch Changes

- Updated dependencies [06d2160]
  - @pnpm/worker@1000.2.0

## 1000.3.16

### Patch Changes

- Updated dependencies [9b9faa5]
- Updated dependencies [fb4da0c]
- Updated dependencies [a514bc0]
  - @pnpm/fs.hard-link-dir@1000.0.2
  - @pnpm/config@1004.4.0
  - @pnpm/lifecycle@1001.0.23
  - @pnpm/worker@1000.1.14
  - @pnpm/link-bins@1000.2.4
  - @pnpm/calc-dep-state@1002.0.7
  - @pnpm/patching.apply-patch@1000.0.7

## 1000.3.15

### Patch Changes

- @pnpm/config@1004.3.1
- @pnpm/calc-dep-state@1002.0.6
- @pnpm/link-bins@1000.2.3
- @pnpm/lifecycle@1001.0.22
- @pnpm/patching.apply-patch@1000.0.7
- @pnpm/read-package-json@1000.1.1
- @pnpm/worker@1000.1.13
- @pnpm/fs.hard-link-dir@1000.0.1

## 1000.3.14

### Patch Changes

- Updated dependencies [e792927]
- Updated dependencies [38e2599]
- Updated dependencies [e792927]
- Updated dependencies [a6856fd]
  - @pnpm/read-package-json@1000.1.0
  - @pnpm/config@1004.3.0
  - @pnpm/types@1000.8.0
  - @pnpm/lifecycle@1001.0.21
  - @pnpm/link-bins@1000.2.2
  - @pnpm/calc-dep-state@1002.0.5
  - @pnpm/core-loggers@1001.0.3
  - @pnpm/store-controller-types@1004.0.2
  - @pnpm/worker@1000.1.12
  - @pnpm/fs.hard-link-dir@1000.0.1
  - @pnpm/patching.apply-patch@1000.0.6

## 1000.3.13

### Patch Changes

- Updated dependencies [affdd5b]
  - @pnpm/link-bins@1000.2.1
  - @pnpm/lifecycle@1001.0.20

## 1000.3.12

### Patch Changes

- 2b0d35f: `@pnpm/worker` should always be a peer dependency.

## 1000.3.11

### Patch Changes

- Updated dependencies [d1edf73]
- Updated dependencies [86b33e9]
- Updated dependencies [adb097c]
  - @pnpm/link-bins@1000.2.0
  - @pnpm/read-package-json@1000.0.11
  - @pnpm/calc-dep-state@1002.0.4
  - @pnpm/config@1004.2.1
  - @pnpm/lifecycle@1001.0.19
  - @pnpm/store-controller-types@1004.0.1
  - @pnpm/patching.apply-patch@1000.0.6
  - @pnpm/worker@1000.1.11
  - @pnpm/fs.hard-link-dir@1000.0.1

## 1000.3.10

### Patch Changes

- Updated dependencies [1a07b8f]
- Updated dependencies [1a07b8f]
- Updated dependencies [1a07b8f]
- Updated dependencies [6f7ac0f]
  - @pnpm/types@1000.7.0
  - @pnpm/link-bins@1000.1.0
  - @pnpm/store-controller-types@1004.0.0
  - @pnpm/config@1004.2.0
  - @pnpm/lifecycle@1001.0.18
  - @pnpm/calc-dep-state@1002.0.3
  - @pnpm/core-loggers@1001.0.2
  - @pnpm/read-package-json@1000.0.10
  - @pnpm/worker@1000.1.10
  - @pnpm/fs.hard-link-dir@1000.0.1
  - @pnpm/patching.apply-patch@1000.0.5

## 1000.3.9

### Patch Changes

- Updated dependencies [623da6f]
- Updated dependencies [cf630a8]
- Updated dependencies [589ac1f]
  - @pnpm/config@1004.1.0
  - @pnpm/lifecycle@1001.0.17
  - @pnpm/worker@1000.1.9
  - @pnpm/calc-dep-state@1002.0.2

## 1000.3.8

### Patch Changes

- @pnpm/calc-dep-state@1002.0.1

## 1000.3.7

### Patch Changes

- Updated dependencies [b217bbb]
- Updated dependencies [b0ead51]
- Updated dependencies [b0ead51]
- Updated dependencies [b3898db]
- Updated dependencies [c8341cc]
- Updated dependencies [b0ead51]
- Updated dependencies [046af72]
- Updated dependencies [b0ead51]
  - @pnpm/config@1004.0.0
  - @pnpm/calc-dep-state@1002.0.0
  - @pnpm/store-controller-types@1003.0.3
  - @pnpm/lifecycle@1001.0.16
  - @pnpm/worker@1000.1.8
  - @pnpm/fs.hard-link-dir@1000.0.1
  - @pnpm/patching.apply-patch@1000.0.4

## 1000.3.6

### Patch Changes

- Updated dependencies [8d175c0]
- Updated dependencies [509948d]
  - @pnpm/config@1003.1.1
  - @pnpm/store-controller-types@1003.0.2
  - @pnpm/lifecycle@1001.0.15
  - @pnpm/worker@1000.1.7
  - @pnpm/fs.hard-link-dir@1000.0.1
  - @pnpm/patching.apply-patch@1000.0.4

## 1000.3.5

### Patch Changes

- 09cf46f: Update `@pnpm/logger` in peer dependencies.
- 36d1448: Set the default `workspaceConcurrency` to `Math.min(os.availableParallelism(), 4)` [#9493](https://github.com/pnpm/pnpm/pull/9493).
- Updated dependencies [b282bd1]
- Updated dependencies [fdb1d98]
- Updated dependencies [e4af08c]
- Updated dependencies [09cf46f]
- Updated dependencies [36d1448]
- Updated dependencies [9362b5f]
- Updated dependencies [5ec7255]
- Updated dependencies [6cf010c]
- Updated dependencies [c24c66e]
  - @pnpm/config@1003.1.0
  - @pnpm/core-loggers@1001.0.1
  - @pnpm/link-bins@1000.0.13
  - @pnpm/patching.apply-patch@1000.0.4
  - @pnpm/fs.hard-link-dir@1000.0.1
  - @pnpm/lifecycle@1001.0.14
  - @pnpm/worker@1000.1.6
  - @pnpm/types@1000.6.0
  - @pnpm/store-controller-types@1003.0.1
  - @pnpm/calc-dep-state@1001.0.13
  - @pnpm/read-package-json@1000.0.9

## 1000.3.4

### Patch Changes

- Updated dependencies [fa1e69b]
  - @pnpm/link-bins@1000.0.12
  - @pnpm/lifecycle@1001.0.13

## 1000.3.3

### Patch Changes

- Updated dependencies [8a9f3a4]
- Updated dependencies [5b73df1]
- Updated dependencies [9c3dd03]
- Updated dependencies [5b73df1]
  - @pnpm/store-controller-types@1003.0.0
  - @pnpm/core-loggers@1001.0.0
  - @pnpm/logger@1001.0.0
  - @pnpm/types@1000.5.0
  - @pnpm/lifecycle@1001.0.12
  - @pnpm/link-bins@1000.0.11
  - @pnpm/calc-dep-state@1001.0.12
  - @pnpm/read-package-json@1000.0.8
  - @pnpm/worker@1000.1.5
  - @pnpm/fs.hard-link-dir@1000.0.0
  - @pnpm/patching.apply-patch@1000.0.3

## 1000.3.2

### Patch Changes

- @pnpm/store-controller-types@1002.0.1
- @pnpm/lifecycle@1001.0.11
- @pnpm/calc-dep-state@1001.0.11
- @pnpm/worker@1000.1.4
- @pnpm/fs.hard-link-dir@1000.0.0
- @pnpm/patching.apply-patch@1000.0.3

## 1000.3.1

### Patch Changes

- Updated dependencies [750ae7d]
- Updated dependencies [72cff38]
- Updated dependencies [750ae7d]
  - @pnpm/types@1000.4.0
  - @pnpm/store-controller-types@1002.0.0
  - @pnpm/core-loggers@1000.2.0
  - @pnpm/lifecycle@1001.0.10
  - @pnpm/calc-dep-state@1001.0.10
  - @pnpm/link-bins@1000.0.10
  - @pnpm/read-package-json@1000.0.7
  - @pnpm/worker@1000.1.3
  - @pnpm/fs.hard-link-dir@1000.0.0
  - @pnpm/patching.apply-patch@1000.0.3

## 1000.3.0

### Minor Changes

- 5f7be64: Rename `pnpm.allowNonAppliedPatches` to `pnpm.allowUnusedPatches`. The old name is still supported but it would print a deprecation warning message.
- 5f7be64: Add `pnpm.ignorePatchFailures` to manage whether pnpm would ignore patch application failures.

  If `ignorePatchFailures` is not set, pnpm would throw an error when patches with exact versions or version ranges fail to apply, and it would ignore failures from name-only patches.

  If `ignorePatchFailures` is explicitly set to `false`, pnpm would throw an error when any type of patch fails to apply.

  If `ignorePatchFailures` is explicitly set to `true`, pnpm would print a warning when any type of patch fails to apply.

### Patch Changes

- Updated dependencies [5f7be64]
- Updated dependencies [5f7be64]
- Updated dependencies [5f7be64]
  - @pnpm/patching.types@1000.1.0
  - @pnpm/types@1000.3.0
  - @pnpm/lifecycle@1001.0.9
  - @pnpm/calc-dep-state@1001.0.9
  - @pnpm/core-loggers@1000.1.5
  - @pnpm/link-bins@1000.0.9
  - @pnpm/read-package-json@1000.0.6
  - @pnpm/store-controller-types@1001.0.5
  - @pnpm/worker@1000.1.2
  - @pnpm/fs.hard-link-dir@1000.0.0
  - @pnpm/patching.apply-patch@1000.0.3

## 1000.2.10

### Patch Changes

- @pnpm/store-controller-types@1001.0.4
- @pnpm/lifecycle@1001.0.8
- @pnpm/calc-dep-state@1001.0.8
- @pnpm/fs.hard-link-dir@1000.0.0
- @pnpm/patching.apply-patch@1000.0.3
- @pnpm/worker@1000.1.1

## 1000.2.9

### Patch Changes

- Updated dependencies [2e05789]
  - @pnpm/worker@1000.1.0

## 1000.2.8

### Patch Changes

- @pnpm/worker@1000.0.8
- @pnpm/calc-dep-state@1001.0.7

## 1000.2.7

### Patch Changes

- Updated dependencies [a5e4965]
- Updated dependencies [453a18a]
  - @pnpm/types@1000.2.1
  - @pnpm/patching.apply-patch@1000.0.3
  - @pnpm/link-bins@1000.0.8
  - @pnpm/lifecycle@1001.0.7
  - @pnpm/calc-dep-state@1001.0.6
  - @pnpm/core-loggers@1000.1.4
  - @pnpm/read-package-json@1000.0.5
  - @pnpm/store-controller-types@1001.0.3
  - @pnpm/worker@1000.0.7
  - @pnpm/fs.hard-link-dir@1000.0.0

## 1000.2.6

### Patch Changes

- Updated dependencies [8fcc221]
  - @pnpm/types@1000.2.0
  - @pnpm/lifecycle@1001.0.6
  - @pnpm/calc-dep-state@1001.0.5
  - @pnpm/core-loggers@1000.1.3
  - @pnpm/link-bins@1000.0.7
  - @pnpm/read-package-json@1000.0.4
  - @pnpm/store-controller-types@1001.0.2
  - @pnpm/worker@1000.0.6
  - @pnpm/fs.hard-link-dir@1000.0.0
  - @pnpm/patching.apply-patch@1000.0.2

## 1000.2.5

### Patch Changes

- 0205498: Print warning about ignored builds of dependencies on repeat install [#9106](https://github.com/pnpm/pnpm/issues/9106).
  - @pnpm/calc-dep-state@1001.0.4

## 1000.2.4

### Patch Changes

- a5b36b7: `pnpm approve-builds` should work after two consecutive `pnpm install` runs [#9083](https://github.com/pnpm/pnpm/pull/9083).

## 1000.2.3

### Patch Changes

- @pnpm/calc-dep-state@1001.0.3

## 1000.2.2

### Patch Changes

- 9843aed: Don't read a package from side-effects cache if it isn't allowed to be built [#9042](https://github.com/pnpm/pnpm/issues/9042).

## 1000.2.1

### Patch Changes

- Updated dependencies [c0d1c01]
  - @pnpm/lifecycle@1001.0.5
  - @pnpm/link-bins@1000.0.6

## 1000.2.0

### Minor Changes

- 7a9473b: Added a new field "pnpm.ignoredBuiltDependencies" for explicitly listing packages that should not be built. When a package is in the list, pnpm will not print an info message about that package not being built [#8935](https://github.com/pnpm/pnpm/issues/8935).

### Patch Changes

- 040e67b: Do not print patched dependencies as ignored dependencies that require a build [#8952](https://github.com/pnpm/pnpm/issues/8952).
- Updated dependencies [b562deb]
  - @pnpm/types@1000.1.1
  - @pnpm/calc-dep-state@1001.0.2
  - @pnpm/lifecycle@1001.0.4
  - @pnpm/core-loggers@1000.1.2
  - @pnpm/link-bins@1000.0.5
  - @pnpm/read-package-json@1000.0.3
  - @pnpm/store-controller-types@1001.0.1
  - @pnpm/worker@1000.0.5
  - @pnpm/patching.apply-patch@1000.0.2
  - @pnpm/fs.hard-link-dir@1000.0.0

## 1000.1.2

### Patch Changes

- Updated dependencies [dde650b]
  - @pnpm/store-controller-types@1001.0.0
  - @pnpm/link-bins@1000.0.4
  - @pnpm/lifecycle@1001.0.3
  - @pnpm/worker@1000.0.4
  - @pnpm/fs.hard-link-dir@1000.0.0
  - @pnpm/patching.apply-patch@1000.0.1

## 1000.1.1

### Patch Changes

- Updated dependencies [9591a18]
  - @pnpm/types@1000.1.0
  - @pnpm/lifecycle@1001.0.2
  - @pnpm/calc-dep-state@1001.0.1
  - @pnpm/core-loggers@1000.1.1
  - @pnpm/link-bins@1000.0.3
  - @pnpm/read-package-json@1000.0.2
  - @pnpm/store-controller-types@1000.1.1
  - @pnpm/worker@1000.0.3
  - @pnpm/fs.hard-link-dir@1000.0.0
  - @pnpm/patching.apply-patch@1000.0.1

## 1000.1.0

### Minor Changes

- 516c4b3: Improve how packages with blocked lifecycle scripts are reported during installation. Always print the list of ignored scripts at the end of the output. Include a hint about how to allow the execution of those packages.
- 4771813: Store the list of ignored builds in `node_modules/.modules.yaml`.

### Patch Changes

- Updated dependencies [516c4b3]
- Updated dependencies [7272992]
  - @pnpm/core-loggers@1000.1.0
  - @pnpm/worker@1000.0.2
  - @pnpm/lifecycle@1001.0.1
  - @pnpm/link-bins@1000.0.2
  - @pnpm/fs.hard-link-dir@1000.0.0
  - @pnpm/patching.apply-patch@1000.0.1

## 1000.0.1

### Patch Changes

- Updated dependencies [6483b64]
- Updated dependencies [3a6a417]
- Updated dependencies [a76da0c]
  - @pnpm/store-controller-types@1000.1.0
  - @pnpm/lifecycle@1001.0.0
  - @pnpm/calc-dep-state@1001.0.0
  - @pnpm/patching.apply-patch@1000.0.1
  - @pnpm/link-bins@1000.0.1
  - @pnpm/read-package-json@1000.0.1
  - @pnpm/worker@1000.0.1
  - @pnpm/fs.hard-link-dir@1000.0.0

## 14.0.6

### Patch Changes

- Updated dependencies [099e6af]
  - @pnpm/worker@2.0.0
  - @pnpm/calc-dep-state@7.0.11
  - @pnpm/store-controller-types@18.1.6
  - @pnpm/lifecycle@17.1.6
  - @pnpm/patching.apply-patch@3.1.2
  - @pnpm/link-bins@10.0.12
  - @pnpm/read-package-json@9.0.10
  - @pnpm/fs.hard-link-dir@4.0.0

## 14.0.5

### Patch Changes

- Updated dependencies [222d10a]
  - @pnpm/worker@1.0.13
  - @pnpm/calc-dep-state@7.0.10
  - @pnpm/lifecycle@17.1.5
  - @pnpm/fs.hard-link-dir@4.0.0
  - @pnpm/patching.apply-patch@3.1.1
  - @pnpm/link-bins@10.0.11

## 14.0.4

### Patch Changes

- @pnpm/worker@1.0.12
- @pnpm/lifecycle@17.1.5
- @pnpm/fs.hard-link-dir@4.0.0
- @pnpm/patching.apply-patch@3.1.1
- @pnpm/link-bins@10.0.11

## 14.0.3

### Patch Changes

- @pnpm/calc-dep-state@7.0.9
- @pnpm/lifecycle@17.1.5
- @pnpm/patching.apply-patch@3.1.1
- @pnpm/link-bins@10.0.11
- @pnpm/read-package-json@9.0.9
- @pnpm/worker@1.0.11
- @pnpm/fs.hard-link-dir@4.0.0

## 14.0.2

### Patch Changes

- Updated dependencies [d500d9f]
  - @pnpm/types@12.2.0
  - @pnpm/lifecycle@17.1.4
  - @pnpm/calc-dep-state@7.0.8
  - @pnpm/core-loggers@10.0.7
  - @pnpm/link-bins@10.0.10
  - @pnpm/read-package-json@9.0.8
  - @pnpm/store-controller-types@18.1.6
  - @pnpm/worker@1.0.10
  - @pnpm/fs.hard-link-dir@4.0.0
  - @pnpm/patching.apply-patch@3.1.0

## 14.0.1

### Patch Changes

- Updated dependencies [7ee59a1]
  - @pnpm/types@12.1.0
  - @pnpm/lifecycle@17.1.3
  - @pnpm/calc-dep-state@7.0.7
  - @pnpm/core-loggers@10.0.6
  - @pnpm/link-bins@10.0.9
  - @pnpm/read-package-json@9.0.7
  - @pnpm/store-controller-types@18.1.5
  - @pnpm/worker@1.0.9
  - @pnpm/fs.hard-link-dir@4.0.0
  - @pnpm/patching.apply-patch@3.1.0

## 14.0.0

### Major Changes

- cb006df: Add ability to apply patch to all versions:
  If the key of `pnpm.patchedDependencies` is a package name without a version (e.g. `pkg`), pnpm will attempt to apply the patch to all versions of
  the package, failure will be skipped.
  If it is a package name and an exact version (e.g. `pkg@x.y.z`), pnpm will attempt to apply the patch to that exact version only, failure will
  cause pnpm to fail.

  If there's only one version of `pkg` installed, `pnpm patch pkg` and subsequent `pnpm patch-commit $edit_dir` will create an entry named `pkg` in
  `pnpm.patchedDependencies`. And pnpm will attempt to apply this patch to other versions of `pkg` in the future.

  If there's multiple versions of `pkg` installed, `pnpm patch pkg` will ask which version to edit and whether to attempt to apply the patch to all.
  If the user chooses to apply the patch to all, `pnpm patch-commit $edit_dir` would create a `pkg` entry in `pnpm.patchedDependencies`.
  If the user chooses not to apply the patch to all, `pnpm patch-commit $edit_dir` would create a `pkg@x.y.z` entry in `pnpm.patchedDependencies` with
  `x.y.z` being the version the user chose to edit.

  If the user runs `pnpm patch pkg@x.y.z` with `x.y.z` being the exact version of `pkg` that has been installed, `pnpm patch-commit $edit_dir` will always
  create a `pkg@x.y.z` entry in `pnpm.patchedDependencies`.

### Patch Changes

- Updated dependencies [cb006df]
  - @pnpm/patching.apply-patch@3.1.0
  - @pnpm/patching.types@1.0.0
  - @pnpm/types@12.0.0
  - @pnpm/calc-dep-state@7.0.6
  - @pnpm/lifecycle@17.1.2
  - @pnpm/core-loggers@10.0.5
  - @pnpm/link-bins@10.0.8
  - @pnpm/read-package-json@9.0.6
  - @pnpm/store-controller-types@18.1.4
  - @pnpm/worker@1.0.8
  - @pnpm/fs.hard-link-dir@4.0.0

## 13.0.8

### Patch Changes

- Updated dependencies [9899576]
  - @pnpm/lifecycle@17.1.1
  - @pnpm/calc-dep-state@7.0.5
  - @pnpm/fs.hard-link-dir@4.0.0
  - @pnpm/patching.apply-patch@3.0.1
  - @pnpm/link-bins@10.0.7

## 13.0.7

### Patch Changes

- Updated dependencies [0ef168b]
  - @pnpm/lifecycle@17.1.0
  - @pnpm/types@11.1.0
  - @pnpm/calc-dep-state@7.0.4
  - @pnpm/core-loggers@10.0.4
  - @pnpm/link-bins@10.0.7
  - @pnpm/read-package-json@9.0.5
  - @pnpm/store-controller-types@18.1.3
  - @pnpm/worker@1.0.7
  - @pnpm/fs.hard-link-dir@4.0.0
  - @pnpm/patching.apply-patch@3.0.1

## 13.0.6

### Patch Changes

- Updated dependencies [afe520d]
  - @pnpm/link-bins@10.0.6
  - @pnpm/worker@1.0.6
  - @pnpm/lifecycle@17.0.8
  - @pnpm/fs.hard-link-dir@4.0.0
  - @pnpm/patching.apply-patch@3.0.1

## 13.0.5

### Patch Changes

- fd884c1: Improve output of the `pnpm patch` command.
- Updated dependencies [dd00eeb]
- Updated dependencies
  - @pnpm/types@11.0.0
  - @pnpm/store-controller-types@18.1.2
  - @pnpm/lifecycle@17.0.7
  - @pnpm/calc-dep-state@7.0.3
  - @pnpm/core-loggers@10.0.3
  - @pnpm/link-bins@10.0.5
  - @pnpm/read-package-json@9.0.4
  - @pnpm/worker@1.0.5
  - @pnpm/fs.hard-link-dir@4.0.0
  - @pnpm/patching.apply-patch@3.0.1

## 13.0.4

### Patch Changes

- Updated dependencies [13e55b2]
  - @pnpm/types@10.1.1
  - @pnpm/lifecycle@17.0.6
  - @pnpm/calc-dep-state@7.0.2
  - @pnpm/core-loggers@10.0.2
  - @pnpm/link-bins@10.0.4
  - @pnpm/read-package-json@9.0.3
  - @pnpm/store-controller-types@18.1.1
  - @pnpm/worker@1.0.4
  - @pnpm/fs.hard-link-dir@4.0.0
  - @pnpm/patching.apply-patch@3.0.1

## 13.0.3

### Patch Changes

- @pnpm/calc-dep-state@7.0.1
- @pnpm/fs.hard-link-dir@4.0.0
- @pnpm/patching.apply-patch@3.0.1
- @pnpm/lifecycle@17.0.5
- @pnpm/link-bins@10.0.3

## 13.0.2

### Patch Changes

- Updated dependencies [80aaa9f]
  - @pnpm/link-bins@10.0.3
  - @pnpm/lifecycle@17.0.5

## 13.0.1

### Patch Changes

- Updated dependencies [0c08e1c]
  - @pnpm/store-controller-types@18.1.0
  - @pnpm/lifecycle@17.0.4
  - @pnpm/worker@1.0.3
  - @pnpm/fs.hard-link-dir@4.0.0
  - @pnpm/patching.apply-patch@3.0.1
  - @pnpm/link-bins@10.0.2

## 13.0.0

### Major Changes

- Breaking changes to the API.

### Patch Changes

- Updated dependencies [45f4262]
- Updated dependencies
  - @pnpm/types@10.1.0
  - @pnpm/calc-dep-state@7.0.0
  - @pnpm/lifecycle@17.0.3
  - @pnpm/core-loggers@10.0.1
  - @pnpm/link-bins@10.0.2
  - @pnpm/read-package-json@9.0.2
  - @pnpm/store-controller-types@18.0.1
  - @pnpm/worker@1.0.2
  - @pnpm/fs.hard-link-dir@4.0.0
  - @pnpm/patching.apply-patch@3.0.1

## 12.0.4

### Patch Changes

- @pnpm/lifecycle@17.0.2
- @pnpm/patching.apply-patch@3.0.1
- @pnpm/link-bins@10.0.1
- @pnpm/read-package-json@9.0.1
- @pnpm/worker@1.0.1

## 12.0.3

### Patch Changes

- Updated dependencies [db1d6ff]
  - @pnpm/deps.graph-sequencer@2.0.1

## 12.0.2

### Patch Changes

- @pnpm/calc-dep-state@6.0.1
- @pnpm/fs.hard-link-dir@4.0.0
- @pnpm/patching.apply-patch@3.0.0
- @pnpm/lifecycle@17.0.1
- @pnpm/link-bins@10.0.0

## 12.0.1

### Patch Changes

- Updated dependencies [bfadc0a]
  - @pnpm/lifecycle@17.0.1

## 12.0.0

### Major Changes

- 43cdd87: Node.js v16 support dropped. Use at least Node.js v18.12.

### Minor Changes

- 1b26210: Print an info message about dependencies that were not built [#7815](https://github.com/pnpm/pnpm/issues/7815).

### Patch Changes

- Updated dependencies [7733f3a]
- Updated dependencies [3ded840]
- Updated dependencies [43cdd87]
- Updated dependencies [11d9ebd]
- Updated dependencies [36dcaa0]
- Updated dependencies [82aac81]
- Updated dependencies [730929e]
  - @pnpm/types@10.0.0
  - @pnpm/worker@1.0.0
  - @pnpm/read-package-json@9.0.0
  - @pnpm/store-controller-types@18.0.0
  - @pnpm/calc-dep-state@6.0.0
  - @pnpm/core-loggers@10.0.0
  - @pnpm/link-bins@10.0.0
  - @pnpm/deps.graph-sequencer@2.0.0
  - @pnpm/patching.apply-patch@3.0.0
  - @pnpm/fs.hard-link-dir@4.0.0
  - @pnpm/lifecycle@17.0.0

## 11.2.12

### Patch Changes

- Updated dependencies [31054a63e]
- Updated dependencies [0c383327e]
  - @pnpm/store-controller-types@17.2.0
  - @pnpm/calc-dep-state@5.0.0
  - @pnpm/lifecycle@16.0.12
  - @pnpm/worker@0.3.14
  - @pnpm/fs.hard-link-dir@3.0.0
  - @pnpm/patching.apply-patch@2.0.5
  - @pnpm/link-bins@9.0.12

## 11.2.11

### Patch Changes

- @pnpm/lifecycle@16.0.11

## 11.2.10

### Patch Changes

- @pnpm/worker@0.3.13

## 11.2.9

### Patch Changes

- Updated dependencies [4d34684f1]
  - @pnpm/types@9.4.2
  - @pnpm/worker@0.3.12
  - @pnpm/calc-dep-state@4.1.5
  - @pnpm/lifecycle@16.0.10
  - @pnpm/core-loggers@9.0.6
  - @pnpm/link-bins@9.0.12
  - @pnpm/read-package-json@8.0.7
  - @pnpm/store-controller-types@17.1.4
  - @pnpm/fs.hard-link-dir@3.0.0
  - @pnpm/patching.apply-patch@2.0.5

## 11.2.8

### Patch Changes

- Updated dependencies
  - @pnpm/types@9.4.1
  - @pnpm/calc-dep-state@4.1.4
  - @pnpm/lifecycle@16.0.9
  - @pnpm/core-loggers@9.0.5
  - @pnpm/link-bins@9.0.11
  - @pnpm/read-package-json@8.0.6
  - @pnpm/store-controller-types@17.1.3
  - @pnpm/worker@0.3.11
  - @pnpm/fs.hard-link-dir@3.0.0
  - @pnpm/patching.apply-patch@2.0.5

## 11.2.7

### Patch Changes

- @pnpm/worker@0.3.10

## 11.2.6

### Patch Changes

- Updated dependencies [1e7bd4af3]
  - @pnpm/worker@0.3.9

## 11.2.5

### Patch Changes

- Updated dependencies [291607c5a]
  - @pnpm/store-controller-types@17.1.2
  - @pnpm/lifecycle@16.0.8
  - @pnpm/worker@0.3.8
  - @pnpm/fs.hard-link-dir@3.0.0
  - @pnpm/patching.apply-patch@2.0.5
  - @pnpm/link-bins@9.0.10

## 11.2.4

### Patch Changes

- b06f50183: Fixed a regression that was shipped with pnpm v8.10.0. Dependencies that were already built should not be rebuilt on repeat install. This issue was introduced via the changes related to [supportedArchitectures](https://github.com/pnpm/pnpm/pull/7214). Related issue [#7268](https://github.com/pnpm/pnpm/issues/7268).

## 11.2.3

### Patch Changes

- @pnpm/lifecycle@16.0.7

## 11.2.2

### Patch Changes

- Updated dependencies [7ea45afbe]
  - @pnpm/store-controller-types@17.1.1
  - @pnpm/worker@0.3.7
  - @pnpm/lifecycle@16.0.6
  - @pnpm/fs.hard-link-dir@3.0.0
  - @pnpm/patching.apply-patch@2.0.5
  - @pnpm/link-bins@9.0.10

## 11.2.1

### Patch Changes

- @pnpm/lifecycle@16.0.5

## 11.2.0

### Minor Changes

- 6390033cd: Directory hard linking moved to the worker.

### Patch Changes

- 43ce9e4a6: `filesIndexFile` may be undefined.
- Updated dependencies [43ce9e4a6]
- Updated dependencies [6390033cd]
- Updated dependencies [6390033cd]
  - @pnpm/store-controller-types@17.1.0
  - @pnpm/types@9.4.0
  - @pnpm/worker@0.3.6
  - @pnpm/fs.hard-link-dir@3.0.0
  - @pnpm/lifecycle@16.0.4
  - @pnpm/core-loggers@9.0.4
  - @pnpm/link-bins@9.0.10
  - @pnpm/read-package-json@8.0.5
  - @pnpm/patching.apply-patch@2.0.5
  - @pnpm/calc-dep-state@4.1.3

## 11.1.2

### Patch Changes

- Updated dependencies [5c8c9196c]
  - @pnpm/link-bins@9.0.9
  - @pnpm/lifecycle@16.0.3

## 11.1.1

### Patch Changes

- 4246f41be: Add package @pnpm/deps.graph-sequencer for better topological sort [#7168](https://github.com/pnpm/pnpm/pull/7168).
- Updated dependencies [4246f41be]
- Updated dependencies [84f81c9ae]
  - @pnpm/deps.graph-sequencer@1.0.0
  - @pnpm/lifecycle@16.0.2

## 11.1.0

### Minor Changes

- d774a3196: Accept an allowBuild function to filter which dependencies may run scripts.

### Patch Changes

- Updated dependencies [d774a3196]
  - @pnpm/types@9.3.0
  - @pnpm/lifecycle@16.0.1
  - @pnpm/core-loggers@9.0.3
  - @pnpm/link-bins@9.0.8
  - @pnpm/read-package-json@8.0.4
  - @pnpm/store-controller-types@17.0.1
  - @pnpm/fs.hard-link-dir@2.0.1
  - @pnpm/patching.apply-patch@2.0.5
  - @pnpm/calc-dep-state@4.1.2

## 11.0.15

### Patch Changes

- Updated dependencies [9caa33d53]
- Updated dependencies [9caa33d53]
  - @pnpm/store-controller-types@17.0.0
  - @pnpm/lifecycle@16.0.0
  - @pnpm/link-bins@9.0.7
  - @pnpm/fs.hard-link-dir@2.0.1
  - @pnpm/patching.apply-patch@2.0.5

## 11.0.14

### Patch Changes

- Updated dependencies [03cdccc6e]
  - @pnpm/store-controller-types@16.1.0
  - @pnpm/lifecycle@15.0.9
  - @pnpm/fs.hard-link-dir@2.0.1
  - @pnpm/patching.apply-patch@2.0.5
  - @pnpm/link-bins@9.0.6

## 11.0.13

### Patch Changes

- @pnpm/lifecycle@15.0.8
- @pnpm/store-controller-types@16.0.1
- @pnpm/fs.hard-link-dir@2.0.1
- @pnpm/patching.apply-patch@2.0.5
- @pnpm/link-bins@9.0.6

## 11.0.12

### Patch Changes

- Updated dependencies [494f87544]
- Updated dependencies [512d71254]
- Updated dependencies [e9aa6f682]
  - @pnpm/store-controller-types@16.0.0
  - @pnpm/patching.apply-patch@2.0.5
  - @pnpm/lifecycle@15.0.7
  - @pnpm/link-bins@9.0.6
  - @pnpm/fs.hard-link-dir@2.0.1

## 11.0.11

### Patch Changes

- Updated dependencies [692197df3]
  - @pnpm/lifecycle@15.0.6

## 11.0.10

### Patch Changes

- Updated dependencies [aa2ae8fe2]
- Updated dependencies [e26d15c6d]
  - @pnpm/types@9.2.0
  - @pnpm/link-bins@9.0.5
  - @pnpm/lifecycle@15.0.5
  - @pnpm/core-loggers@9.0.2
  - @pnpm/read-package-json@8.0.3
  - @pnpm/store-controller-types@15.0.2
  - @pnpm/fs.hard-link-dir@2.0.1
  - @pnpm/patching.apply-patch@2.0.4
  - @pnpm/calc-dep-state@4.1.1

## 11.0.9

### Patch Changes

- Updated dependencies [16bbac8d5]
  - @pnpm/calc-dep-state@4.1.0

## 11.0.8

### Patch Changes

- @pnpm/link-bins@9.0.4
- @pnpm/lifecycle@15.0.4

## 11.0.7

### Patch Changes

- Updated dependencies [dddb8ad71]
  - @pnpm/lifecycle@15.0.3
  - @pnpm/fs.hard-link-dir@2.0.1
  - @pnpm/patching.apply-patch@2.0.4
  - @pnpm/link-bins@9.0.3

## 11.0.6

### Patch Changes

- Updated dependencies [3b6930263]
  - @pnpm/patching.apply-patch@2.0.4
  - @pnpm/fs.hard-link-dir@2.0.1
  - @pnpm/lifecycle@15.0.2
  - @pnpm/link-bins@9.0.3

## 11.0.5

### Patch Changes

- @pnpm/calc-dep-state@4.0.2
- @pnpm/lifecycle@15.0.2
- @pnpm/patching.apply-patch@2.0.3
- @pnpm/link-bins@9.0.3
- @pnpm/read-package-json@8.0.2
- @pnpm/fs.hard-link-dir@2.0.1

## 11.0.4

### Patch Changes

- Updated dependencies [47f529ebf]
  - @pnpm/patching.apply-patch@2.0.2
  - @pnpm/link-bins@9.0.2
  - @pnpm/fs.hard-link-dir@2.0.1
  - @pnpm/lifecycle@15.0.1

## 11.0.3

### Patch Changes

- Updated dependencies [a9e0b7cbf]
- Updated dependencies [6ce3424a9]
  - @pnpm/types@9.1.0
  - @pnpm/lifecycle@15.0.1
  - @pnpm/core-loggers@9.0.1
  - @pnpm/link-bins@9.0.1
  - @pnpm/read-package-json@8.0.1
  - @pnpm/store-controller-types@15.0.1
  - @pnpm/calc-dep-state@4.0.1
  - @pnpm/fs.hard-link-dir@2.0.1
  - @pnpm/patching.apply-patch@2.0.1

## 11.0.2

### Patch Changes

- 3fa14d7e4: Show cyclic workspace dependency details [#5059](https://github.com/pnpm/pnpm/issues/5059).

## 11.0.1

### Patch Changes

- d43ccc44d: Update `@pnpm/graph-sequencer`.
- Updated dependencies [64d0f47ff]
  - @pnpm/fs.hard-link-dir@2.0.1

## 11.0.0

### Major Changes

- eceaa8b8b: Node.js 14 support dropped.

### Patch Changes

- Updated dependencies [eceaa8b8b]
  - @pnpm/read-package-json@8.0.0
  - @pnpm/store-controller-types@15.0.0
  - @pnpm/calc-dep-state@4.0.0
  - @pnpm/core-loggers@9.0.0
  - @pnpm/link-bins@9.0.0
  - @pnpm/patching.apply-patch@2.0.0
  - @pnpm/fs.hard-link-dir@2.0.0
  - @pnpm/lifecycle@15.0.0
  - @pnpm/types@9.0.0

## 10.1.9

### Patch Changes

- Updated dependencies [685b3a7ea]
  - @pnpm/link-bins@8.0.11

## 10.1.8

### Patch Changes

- Updated dependencies [f9c30c6d7]
  - @pnpm/link-bins@8.0.10

## 10.1.7

### Patch Changes

- @pnpm/link-bins@8.0.9
- @pnpm/lifecycle@14.1.7
- @pnpm/fs.hard-link-dir@1.0.3

## 10.1.6

### Patch Changes

- @pnpm/store-controller-types@14.3.1
- @pnpm/fs.hard-link-dir@1.0.3
- @pnpm/lifecycle@14.1.6
- @pnpm/link-bins@8.0.8

## 10.1.5

### Patch Changes

- Updated dependencies [6add01403]
- Updated dependencies [5c4eb0fc3]
  - @pnpm/fs.hard-link-dir@1.0.3

## 10.1.4

### Patch Changes

- Updated dependencies [78d4cf1f7]
  - @pnpm/fs.hard-link-dir@1.0.2

## 10.1.3

### Patch Changes

- Updated dependencies [90d26c449]
- Updated dependencies [00d86db16]
  - @pnpm/link-bins@8.0.8
  - @pnpm/fs.hard-link-dir@1.0.1
  - @pnpm/lifecycle@14.1.5

## 10.1.2

### Patch Changes

- Updated dependencies [2ae1c449d]
- Updated dependencies [4008a5236]
  - @pnpm/patching.apply-patch@1.0.0
  - @pnpm/link-bins@8.0.7

## 10.1.1

### Patch Changes

- Updated dependencies [891a8d763]
- Updated dependencies [c7b05cd9a]
  - @pnpm/store-controller-types@14.3.0
  - @pnpm/lifecycle@14.1.5
  - @pnpm/calc-dep-state@3.0.2
  - @pnpm/error@4.0.1
  - @pnpm/link-bins@8.0.6
  - @pnpm/read-package-json@7.0.5
  - @pnpm/fs.hard-link-dir@1.0.0

## 10.1.0

### Minor Changes

- 3360c9f4b: When the hoisted `node-linker` is used, pnpm should not build the same package multiple times during installation. If a package is present at multiple locations because hoisting could not hoist them to a single directory, then the package should only built in one of the locations and copied to the rest.

### Patch Changes

- Updated dependencies [b77651d14]
- Updated dependencies [bc18d33fe]
- Updated dependencies [2458741fa]
- Updated dependencies [c9d3970e3]
- Updated dependencies [6b00a8325]
  - @pnpm/types@8.10.0
  - @pnpm/link-bins@8.0.5
  - @pnpm/store-controller-types@14.2.0
  - @pnpm/fs.hard-link-dir@1.0.0
  - @pnpm/lifecycle@14.1.4
  - @pnpm/core-loggers@8.0.3
  - @pnpm/read-package-json@7.0.4

## 10.0.7

### Patch Changes

- Updated dependencies [f5c377a8d]
  - @pnpm/lifecycle@14.1.3

## 10.0.6

### Patch Changes

- Updated dependencies [a9d59d8bc]
- Updated dependencies [93558ce68]
  - @pnpm/link-bins@8.0.4
  - @pnpm/read-package-json@7.0.3
  - @pnpm/lifecycle@14.1.2

## 10.0.5

### Patch Changes

- @pnpm/link-bins@8.0.3
- @pnpm/lifecycle@14.1.1

## 10.0.4

### Patch Changes

- Updated dependencies [1d04e663b]
  - @pnpm/lifecycle@14.1.0

## 10.0.3

### Patch Changes

- @pnpm/lifecycle@14.0.3

## 10.0.2

### Patch Changes

- Updated dependencies [a4c58d424]
- Updated dependencies [702e847c1]
  - @pnpm/lifecycle@14.0.2
  - @pnpm/types@8.9.0
  - @pnpm/core-loggers@8.0.2
  - @pnpm/link-bins@8.0.2
  - @pnpm/read-package-json@7.0.2
  - @pnpm/store-controller-types@14.1.5

## 10.0.1

### Patch Changes

- Updated dependencies [844e82f3a]
  - @pnpm/types@8.8.0
  - @pnpm/core-loggers@8.0.1
  - @pnpm/lifecycle@14.0.1
  - @pnpm/link-bins@8.0.1
  - @pnpm/read-package-json@7.0.1
  - @pnpm/store-controller-types@14.1.4

## 10.0.0

### Major Changes

- 043d988fc: Breaking change to the API. Defaul export is not used.
- f884689e0: Require `@pnpm/logger` v5.

### Patch Changes

- Updated dependencies [043d988fc]
- Updated dependencies [f884689e0]
  - @pnpm/error@4.0.0
  - @pnpm/lifecycle@14.0.0
  - @pnpm/link-bins@8.0.0
  - @pnpm/core-loggers@8.0.0
  - @pnpm/read-package-json@7.0.0

## 9.3.11

### Patch Changes

- @pnpm/link-bins@7.2.10
- @pnpm/lifecycle@13.1.12

## 9.3.10

### Patch Changes

- Updated dependencies [3ae888c28]
  - @pnpm/core-loggers@7.1.0
  - @pnpm/lifecycle@13.1.11
  - @pnpm/link-bins@7.2.9

## 9.3.9

### Patch Changes

- Updated dependencies [e8a631bf0]
- Updated dependencies [5eb41a551]
  - @pnpm/error@3.1.0
  - @pnpm/link-bins@7.2.8
  - @pnpm/read-package-json@6.0.11
  - @pnpm/lifecycle@13.1.10

## 9.3.8

### Patch Changes

- Updated dependencies [d665f3ff7]
  - @pnpm/types@8.7.0
  - @pnpm/core-loggers@7.0.8
  - @pnpm/lifecycle@13.1.9
  - @pnpm/link-bins@7.2.7
  - @pnpm/read-package-json@6.0.10
  - @pnpm/store-controller-types@14.1.3

## 9.3.7

### Patch Changes

- Updated dependencies [156cc1ef6]
  - @pnpm/types@8.6.0
  - @pnpm/core-loggers@7.0.7
  - @pnpm/lifecycle@13.1.8
  - @pnpm/link-bins@7.2.6
  - @pnpm/read-package-json@6.0.9
  - @pnpm/store-controller-types@14.1.2

## 9.3.6

### Patch Changes

- Updated dependencies [07bc24ad1]
- Updated dependencies [07bc24ad1]
  - @pnpm/link-bins@7.2.5
  - @pnpm/read-package-json@6.0.8
  - @pnpm/lifecycle@13.1.7

## 9.3.5

### Patch Changes

- Updated dependencies [32915f0e4]
  - @pnpm/store-controller-types@14.1.1
  - @pnpm/lifecycle@13.1.6
  - @pnpm/link-bins@7.2.4

## 9.3.4

### Patch Changes

- 39c040127: upgrade various dependencies
- 8103f92bd: Use a patched version of ramda to fix deprecation warnings on Node.js 16. Related issue: https://github.com/ramda/ramda/pull/3270
- Updated dependencies [8103f92bd]
- Updated dependencies [65c4260de]
  - @pnpm/link-bins@7.2.4
  - @pnpm/store-controller-types@14.1.0
  - @pnpm/lifecycle@13.1.5

## 9.3.3

### Patch Changes

- Updated dependencies [c90798461]
  - @pnpm/types@8.5.0
  - @pnpm/core-loggers@7.0.6
  - @pnpm/lifecycle@13.1.4
  - @pnpm/link-bins@7.2.3
  - @pnpm/read-package-json@6.0.7
  - @pnpm/store-controller-types@14.0.2

## 9.3.2

### Patch Changes

- @pnpm/link-bins@7.2.2
- @pnpm/lifecycle@13.1.3

## 9.3.1

### Patch Changes

- @pnpm/link-bins@7.2.1

## 9.3.0

### Minor Changes

- 28f000509: A new setting supported: `prefer-symlinked-executables`. When `true`, pnpm will create symlinks to executables in
  `node_modules/.bin` instead of command shims (but on POSIX systems only).

  This setting is `true` by default when `node-linker` is set to `hoisted`.

  Related issue: [#4782](https://github.com/pnpm/pnpm/issues/4782).

### Patch Changes

- Updated dependencies [28f000509]
  - @pnpm/link-bins@7.2.0

## 9.2.4

### Patch Changes

- @pnpm/link-bins@7.1.7

## 9.2.3

### Patch Changes

- 5f643f23b: Update ramda to v0.28.
- Updated dependencies [5f643f23b]
  - @pnpm/link-bins@7.1.6
  - @pnpm/lifecycle@13.1.2

## 9.2.2

### Patch Changes

- 00c12fa53: Throw an error if a patch couldn't be applied.

## 9.2.1

### Patch Changes

- 8e5b77ef6: Update the dependencies when a patch file is modified.
- 285ff09ba: Patch packages even when scripts are ignored.
- Updated dependencies [285ff09ba]
- Updated dependencies [8e5b77ef6]
  - @pnpm/calc-dep-state@3.0.1
  - @pnpm/types@8.4.0
  - @pnpm/core-loggers@7.0.5
  - @pnpm/lifecycle@13.1.1
  - @pnpm/link-bins@7.1.5
  - @pnpm/read-package-json@6.0.6
  - @pnpm/store-controller-types@14.0.1

## 9.2.0

### Minor Changes

- 2a34b21ce: Support packages patching.

### Patch Changes

- Updated dependencies [2a34b21ce]
- Updated dependencies [2a34b21ce]
- Updated dependencies [2a34b21ce]
  - @pnpm/types@8.3.0
  - @pnpm/lifecycle@13.1.0
  - @pnpm/calc-dep-state@3.0.0
  - @pnpm/store-controller-types@14.0.0
  - @pnpm/core-loggers@7.0.4
  - @pnpm/link-bins@7.1.4
  - @pnpm/read-package-json@6.0.5

## 9.1.5

### Patch Changes

- 0abfe1718: `requiresBuild` may be of any value. This is just a workaround to a typing issue. `requiresBuild` will always be boolean.
- Updated dependencies [fb5bbfd7a]
  - @pnpm/types@8.2.0
  - @pnpm/core-loggers@7.0.3
  - @pnpm/lifecycle@13.0.5
  - @pnpm/link-bins@7.1.3
  - @pnpm/read-package-json@6.0.4
  - @pnpm/store-controller-types@13.0.4

## 9.1.4

### Patch Changes

- Updated dependencies [4d39e4a0c]
  - @pnpm/types@8.1.0
  - @pnpm/core-loggers@7.0.2
  - @pnpm/lifecycle@13.0.4
  - @pnpm/link-bins@7.1.2
  - @pnpm/read-package-json@6.0.3
  - @pnpm/store-controller-types@13.0.3

## 9.1.3

### Patch Changes

- 6756c2b02: It should be possible to install a git-hosted package that has no `package.json` file [#4822](https://github.com/pnpm/pnpm/issues/4822).
- Updated dependencies [6756c2b02]
  - @pnpm/store-controller-types@13.0.2
  - @pnpm/lifecycle@13.0.3
  - @pnpm/link-bins@7.1.1

## 9.1.2

### Patch Changes

- 971f2c4a5: Improve the performance of the build sequence calculation step.

## 9.1.1

### Patch Changes

- Updated dependencies [18ba5e2c0]
  - @pnpm/types@8.0.1
  - @pnpm/core-loggers@7.0.1
  - @pnpm/lifecycle@13.0.2
  - @pnpm/link-bins@7.1.1
  - @pnpm/read-package-json@6.0.2
  - @pnpm/store-controller-types@13.0.1

## 9.1.0

### Minor Changes

- 8fa95fd86: New option added: `extraNodePaths`.

### Patch Changes

- 2109f2e8e: Use `@pnpm/graph-sequencer` instead of `graph-sequencer`.
- Updated dependencies [8fa95fd86]
  - @pnpm/link-bins@7.1.0
  - @pnpm/lifecycle@13.0.1
  - @pnpm/calc-dep-state@2.0.1
  - @pnpm/read-package-json@6.0.1

## 9.0.0

### Major Changes

- 516859178: `extendNodePath` removed.
- 542014839: Node.js 12 is not supported.

### Patch Changes

- Updated dependencies [516859178]
- Updated dependencies [d504dc380]
- Updated dependencies [542014839]
- Updated dependencies [d999a0801]
  - @pnpm/link-bins@7.0.0
  - @pnpm/types@8.0.0
  - @pnpm/calc-dep-state@2.0.0
  - @pnpm/core-loggers@7.0.0
  - @pnpm/lifecycle@13.0.0
  - @pnpm/read-package-json@6.0.0
  - @pnpm/store-controller-types@13.0.0

## 8.0.3

### Patch Changes

- Updated dependencies [5c525db13]
  - @pnpm/store-controller-types@12.0.0
  - @pnpm/link-bins@6.2.12
  - @pnpm/read-package-json@5.0.12
  - @pnpm/lifecycle@12.1.7

## 8.0.2

### Patch Changes

- Updated dependencies [b138d048c]
  - @pnpm/types@7.10.0
  - @pnpm/core-loggers@6.1.4
  - @pnpm/lifecycle@12.1.6
  - @pnpm/link-bins@6.2.11
  - @pnpm/read-package-json@5.0.11
  - @pnpm/store-controller-types@11.0.12

## 8.0.1

### Patch Changes

- Updated dependencies [7ae349cd3]
  - @pnpm/lifecycle@12.1.5

## 8.0.0

### Major Changes

- 1cadc231a: New required option added: `depsStateCache`.

### Patch Changes

- Updated dependencies [1cadc231a]
  - @pnpm/calc-dep-state@1.0.0
  - @pnpm/link-bins@6.2.10

## 7.2.5

### Patch Changes

- Updated dependencies [26cd01b88]
  - @pnpm/types@7.9.0
  - @pnpm/lifecycle@12.1.4
  - @pnpm/core-loggers@6.1.3
  - @pnpm/link-bins@6.2.9
  - @pnpm/read-package-json@5.0.10
  - @pnpm/store-controller-types@11.0.11

## 7.2.4

### Patch Changes

- ea24c69fe: `@pnpm/logger` should be a peer dependency.

## 7.2.3

### Patch Changes

- Updated dependencies [701ea0746]
- Updated dependencies [b5734a4a7]
  - @pnpm/link-bins@6.2.8
  - @pnpm/types@7.8.0
  - @pnpm/core-loggers@6.1.2
  - @pnpm/lifecycle@12.1.3
  - @pnpm/read-package-json@5.0.9
  - @pnpm/store-controller-types@11.0.10

## 7.2.2

### Patch Changes

- Updated dependencies [6493e0c93]
  - @pnpm/types@7.7.1
  - @pnpm/core-loggers@6.1.1
  - @pnpm/lifecycle@12.1.2
  - @pnpm/link-bins@6.2.7
  - @pnpm/read-package-json@5.0.8
  - @pnpm/store-controller-types@11.0.9

## 7.2.1

### Patch Changes

- Updated dependencies [ba9b2eba1]
- Updated dependencies [ba9b2eba1]
  - @pnpm/core-loggers@6.1.0
  - @pnpm/types@7.7.0
  - @pnpm/lifecycle@12.1.1
  - @pnpm/link-bins@6.2.6
  - @pnpm/read-package-json@5.0.7
  - @pnpm/store-controller-types@11.0.8

## 7.2.0

### Minor Changes

- 002778559: New setting added: `scriptsPrependNodePath`. This setting can be `true`, `false`, or `warn-only`.
  When `true`, the path to the `node` executable with which pnpm executed is prepended to the `PATH` of the scripts.
  When `warn-only`, pnpm will print a warning if the scripts run with a `node` binary that differs from the `node` binary executing the pnpm CLI.

### Patch Changes

- Updated dependencies [002778559]
  - @pnpm/lifecycle@12.1.0

## 7.1.7

### Patch Changes

- Updated dependencies [bb0f8bc16]
  - @pnpm/link-bins@6.2.5

## 7.1.6

### Patch Changes

- Updated dependencies [302ae4f6f]
- Updated dependencies [fa03cbdc8]
  - @pnpm/types@7.6.0
  - @pnpm/lifecycle@12.0.2
  - @pnpm/core-loggers@6.0.6
  - @pnpm/link-bins@6.2.4
  - @pnpm/read-package-json@5.0.6
  - @pnpm/store-controller-types@11.0.7

## 7.1.5

### Patch Changes

- Updated dependencies [5b90ab98f]
  - @pnpm/lifecycle@12.0.1

## 7.1.4

### Patch Changes

- Updated dependencies [4ab87844a]
- Updated dependencies [4ab87844a]
- Updated dependencies [37dcfceeb]
- Updated dependencies [4ab87844a]
  - @pnpm/types@7.5.0
  - @pnpm/lifecycle@12.0.0
  - @pnpm/core-loggers@6.0.5
  - @pnpm/link-bins@6.2.3
  - @pnpm/read-package-json@5.0.5
  - @pnpm/store-controller-types@11.0.6

## 7.1.3

### Patch Changes

- Updated dependencies [a916accec]
  - @pnpm/link-bins@6.2.2

## 7.1.2

### Patch Changes

- Updated dependencies [6375cdce0]
  - @pnpm/link-bins@6.2.1

## 7.1.1

### Patch Changes

- Updated dependencies [4a4d42d8f]
  - @pnpm/lifecycle@11.0.5

## 7.1.0

### Minor Changes

- c7081cbb4: New option added: `extendNodePath`. When it is set to `false`, pnpm does not set the `NODE_PATH` environment variable in the command shims.

### Patch Changes

- Updated dependencies [0d4a7c69e]
- Updated dependencies [c7081cbb4]
  - @pnpm/link-bins@6.2.0

## 7.0.10

### Patch Changes

- Updated dependencies [83e23601e]
- Updated dependencies [553a5d840]
  - @pnpm/link-bins@6.1.0

## 7.0.9

### Patch Changes

- @pnpm/link-bins@6.0.8

## 7.0.8

### Patch Changes

- 6208e2a71: Link own binaries of package before running its lifecycle scripts.

## 7.0.7

### Patch Changes

- @pnpm/link-bins@6.0.7

## 7.0.6

### Patch Changes

- Updated dependencies [b734b45ea]
  - @pnpm/types@7.4.0
  - @pnpm/core-loggers@6.0.4
  - @pnpm/lifecycle@11.0.4
  - @pnpm/link-bins@6.0.6
  - @pnpm/read-package-json@5.0.4
  - @pnpm/store-controller-types@11.0.5

## 7.0.5

### Patch Changes

- Updated dependencies [7af16a011]
  - @pnpm/lifecycle@11.0.3

## 7.0.4

### Patch Changes

- Updated dependencies [8e76690f4]
  - @pnpm/types@7.3.0
  - @pnpm/core-loggers@6.0.3
  - @pnpm/lifecycle@11.0.2
  - @pnpm/link-bins@6.0.5
  - @pnpm/read-package-json@5.0.3
  - @pnpm/store-controller-types@11.0.4

## 7.0.3

### Patch Changes

- Updated dependencies [724c5abd8]
  - @pnpm/types@7.2.0
  - @pnpm/core-loggers@6.0.2
  - @pnpm/lifecycle@11.0.1
  - @pnpm/link-bins@6.0.4
  - @pnpm/read-package-json@5.0.2
  - @pnpm/store-controller-types@11.0.3

## 7.0.2

### Patch Changes

- a1a03d145: Import only the required functions from ramda.
- Updated dependencies [a1a03d145]
  - @pnpm/link-bins@6.0.3

## 7.0.1

### Patch Changes

- @pnpm/link-bins@6.0.2

## 7.0.0

### Major Changes

- e6a2654a2: `prepare` scripts of Git-hosted packages are not executed (they are executed during fetching by `@pnpm/git-fetcher`).

### Patch Changes

- Updated dependencies [e6a2654a2]
  - @pnpm/lifecycle@11.0.0
  - @pnpm/store-controller-types@11.0.2

## 6.0.1

### Patch Changes

- 1a9b4f812: Fix incorrect return in getSubgraphToBuild
- Updated dependencies [97c64bae4]
  - @pnpm/types@7.1.0
  - @pnpm/link-bins@6.0.1
  - @pnpm/core-loggers@6.0.1
  - @pnpm/lifecycle@10.0.1
  - @pnpm/read-package-json@5.0.1
  - @pnpm/store-controller-types@11.0.1

## 6.0.0

### Major Changes

- 97b986fbc: Node.js 10 support is dropped. At least Node.js 12.17 is required for the package to work.

### Patch Changes

- Updated dependencies [6871d74b2]
- Updated dependencies [06c6c9959]
- Updated dependencies [97b986fbc]
- Updated dependencies [90487a3a8]
- Updated dependencies [f2bb5cbeb]
  - @pnpm/constants@5.0.0
  - @pnpm/link-bins@6.0.0
  - @pnpm/core-loggers@6.0.0
  - @pnpm/lifecycle@10.0.0
  - @pnpm/read-package-json@5.0.0
  - @pnpm/store-controller-types@11.0.0
  - @pnpm/types@7.0.0

## 5.2.12

### Patch Changes

- Updated dependencies [d853fb14a]
- Updated dependencies [d853fb14a]
- Updated dependencies [d853fb14a]
  - @pnpm/lifecycle@9.6.5
  - @pnpm/link-bins@5.3.25
  - @pnpm/read-package-json@4.0.0

## 5.2.11

### Patch Changes

- Updated dependencies [6350a3381]
  - @pnpm/link-bins@5.3.24

## 5.2.10

### Patch Changes

- Updated dependencies [8d1dfa89c]
  - @pnpm/store-controller-types@10.0.0

## 5.2.9

### Patch Changes

- Updated dependencies [a78e5c47f]
  - @pnpm/link-bins@5.3.23

## 5.2.8

### Patch Changes

- @pnpm/link-bins@5.3.22

## 5.2.7

### Patch Changes

- Updated dependencies [9a9bc67d2]
  - @pnpm/lifecycle@9.6.4

## 5.2.6

### Patch Changes

- Updated dependencies [9ad8c27bf]
  - @pnpm/types@6.4.0
  - @pnpm/core-loggers@5.0.3
  - @pnpm/lifecycle@9.6.3
  - @pnpm/link-bins@5.3.21
  - @pnpm/read-package-json@3.1.9
  - @pnpm/store-controller-types@9.2.1

## 5.2.5

### Patch Changes

- Updated dependencies [8698a7060]
  - @pnpm/store-controller-types@9.2.0

## 5.2.4

### Patch Changes

- @pnpm/link-bins@5.3.20
- @pnpm/read-package-json@3.1.8
- @pnpm/lifecycle@9.6.2

## 5.2.3

### Patch Changes

- @pnpm/link-bins@5.3.19

## 5.2.2

### Patch Changes

- @pnpm/link-bins@5.3.18

## 5.2.1

### Patch Changes

- Updated dependencies [b5d694e7f]
  - @pnpm/types@6.3.1
  - @pnpm/core-loggers@5.0.2
  - @pnpm/lifecycle@9.6.1
  - @pnpm/link-bins@5.3.17
  - @pnpm/read-package-json@3.1.7
  - @pnpm/store-controller-types@9.1.2

## 5.2.0

### Minor Changes

- 50b360ec1: A new option added for specifying the shell to use, when running scripts: scriptShell.

### Patch Changes

- Updated dependencies [50b360ec1]
  - @pnpm/lifecycle@9.6.0

## 5.1.2

### Patch Changes

- Updated dependencies [d54043ee4]
- Updated dependencies [fcdad632f]
- Updated dependencies [212671848]
  - @pnpm/types@6.3.0
  - @pnpm/constants@4.1.0
  - @pnpm/read-package-json@3.1.6
  - @pnpm/core-loggers@5.0.1
  - @pnpm/lifecycle@9.5.1
  - @pnpm/link-bins@5.3.16
  - @pnpm/store-controller-types@9.1.1

## 5.1.1

### Patch Changes

- Updated dependencies [fb863fae4]
  - @pnpm/link-bins@5.3.15

## 5.1.0

### Minor Changes

- f591fdeeb: New option added: extraEnv. extraEnv allows to pass environment variables that will be set for the child process.

### Patch Changes

- Updated dependencies [f591fdeeb]
- Updated dependencies [f591fdeeb]
  - @pnpm/lifecycle@9.5.0

## 5.0.19

### Patch Changes

- Updated dependencies [51311d3ba]
  - @pnpm/link-bins@5.3.14

## 5.0.18

### Patch Changes

- 203e65ac8: The INIT_CWD env variable is always set to the lockfile directory, for scripts of dependencies.
- Updated dependencies [203e65ac8]
  - @pnpm/lifecycle@9.4.0

## 5.0.17

### Patch Changes

- Updated dependencies [23cf3c88b]
  - @pnpm/lifecycle@9.3.0

## 5.0.16

### Patch Changes

- Updated dependencies [0a6544043]
  - @pnpm/store-controller-types@9.1.0

## 5.0.15

### Patch Changes

- Updated dependencies [86cd72de3]
- Updated dependencies [86cd72de3]
  - @pnpm/core-loggers@5.0.0
  - @pnpm/store-controller-types@9.0.0
  - @pnpm/lifecycle@9.2.5

## 5.0.14

### Patch Changes

- @pnpm/link-bins@5.3.13
- @pnpm/read-package-json@3.1.5
- @pnpm/lifecycle@9.2.4

## 5.0.13

### Patch Changes

- Updated dependencies [9f5803187]
  - @pnpm/read-package-json@3.1.4
  - @pnpm/lifecycle@9.2.3
  - @pnpm/link-bins@5.3.12

## 5.0.12

### Patch Changes

- @pnpm/link-bins@5.3.11

## 5.0.11

### Patch Changes

- @pnpm/link-bins@5.3.10

## 5.0.10

### Patch Changes

- @pnpm/link-bins@5.3.9

## 5.0.9

### Patch Changes

- a2ef8084f: Use the same versions of dependencies across the pnpm monorepo.
- Updated dependencies [a2ef8084f]
  - @pnpm/lifecycle@9.2.2
  - @pnpm/link-bins@5.3.8

## 5.0.8

### Patch Changes

- Updated dependencies [9a908bc07]
- Updated dependencies [9a908bc07]
  - @pnpm/core-loggers@4.2.0
  - @pnpm/lifecycle@9.2.1

## 5.0.7

### Patch Changes

- Updated dependencies [76aaead32]
  - @pnpm/lifecycle@9.2.0

## 5.0.6

### Patch Changes

- Updated dependencies [db17f6f7b]
  - @pnpm/types@6.2.0
  - @pnpm/core-loggers@4.1.2
  - @pnpm/lifecycle@9.1.3
  - @pnpm/link-bins@5.3.7
  - @pnpm/read-package-json@3.1.3
  - @pnpm/store-controller-types@8.0.2

## 5.0.5

### Patch Changes

- @pnpm/link-bins@5.3.6

## 5.0.4

### Patch Changes

- Updated dependencies [71a8c8ce3]
- Updated dependencies [e1ca9fc13]
  - @pnpm/types@6.1.0
  - @pnpm/link-bins@5.3.5
  - @pnpm/core-loggers@4.1.1
  - @pnpm/lifecycle@9.1.2
  - @pnpm/read-package-json@3.1.2
  - @pnpm/store-controller-types@8.0.1

## 5.0.3

### Patch Changes

- @pnpm/link-bins@5.3.4

## 5.0.2

### Patch Changes

- d3ddd023c: Update p-limit to v3.
- Updated dependencies [d3ddd023c]
- Updated dependencies [2ebb7af33]
- Updated dependencies [68d8dc68f]
  - @pnpm/lifecycle@9.1.1
  - @pnpm/core-loggers@4.1.0

## 5.0.1

### Patch Changes

- Updated dependencies [8094b2a62]
  - @pnpm/lifecycle@9.1.0

## 5.0.0

### Major Changes

- bb59db642: `peripheralLocation` in `DependenciesGraphNode` renamed to `dir`.
- a5febb913: The upload function of the store controller accepts `opts.filesIndexFile` instead of `opts.packageId`.
- e3990787a: Rename NodeModules to Modules in option names.

### Minor Changes

- 9b1b520d9: `packageId` removed from `DependenciesGraphNode`.

### Patch Changes

- Updated dependencies [b5f66c0f2]
- Updated dependencies [ca9f50844]
- Updated dependencies [16d1ac0fd]
- Updated dependencies [f516d266c]
- Updated dependencies [da091c711]
- Updated dependencies [f35a3ec1c]
- Updated dependencies [42e6490d1]
- Updated dependencies [a5febb913]
- Updated dependencies [b6a82072e]
- Updated dependencies [802d145fc]
- Updated dependencies [a5febb913]
- Updated dependencies [a5febb913]
- Updated dependencies [4f5801b1c]
- Updated dependencies [a5febb913]
- Updated dependencies [e3990787a]
  - @pnpm/constants@4.0.0
  - @pnpm/store-controller-types@8.0.0
  - @pnpm/types@6.0.0
  - @pnpm/lifecycle@9.0.0
  - @pnpm/core-loggers@4.0.2
  - @pnpm/link-bins@5.3.3
  - @pnpm/read-package-json@3.1.1

## 5.0.0-alpha.5

### Major Changes

- a5febb913: The upload function of the store controller accepts `opts.filesIndexFile` instead of `opts.packageId`.

### Patch Changes

- Updated dependencies [ca9f50844]
- Updated dependencies [16d1ac0fd]
- Updated dependencies [a5febb913]
- Updated dependencies [a5febb913]
- Updated dependencies [a5febb913]
- Updated dependencies [a5febb913]
  - @pnpm/constants@4.0.0-alpha.1
  - @pnpm/store-controller-types@8.0.0-alpha.4

## 5.0.0-alpha.4

### Major Changes

- e3990787: Rename NodeModules to Modules in option names.

### Patch Changes

- Updated dependencies [da091c71]
- Updated dependencies [e3990787]
  - @pnpm/store-controller-types@8.0.0-alpha.3
  - @pnpm/types@6.0.0-alpha.0
  - @pnpm/lifecycle@9.0.0-alpha.1
  - @pnpm/core-loggers@4.0.2-alpha.0
  - @pnpm/link-bins@5.3.3-alpha.0
  - @pnpm/read-package-json@3.1.1-alpha.0

## 4.1.15-alpha.3

### Patch Changes

- Updated dependencies [b5f66c0f2]
  - @pnpm/constants@4.0.0-alpha.0

## 4.1.14-alpha.2

### Patch Changes

- Updated dependencies [f35a3ec1c]
- Updated dependencies [42e6490d1]
  - @pnpm/lifecycle@8.2.0-alpha.0
  - @pnpm/store-controller-types@8.0.0-alpha.2

## 4.1.14-alpha.1

### Patch Changes

- Updated dependencies [4f62d0383]
  - @pnpm/store-controller-types@8.0.0-alpha.1

## 4.1.14-alpha.0

### Patch Changes

- Updated dependencies [91c4b5954]
  - @pnpm/store-controller-types@8.0.0-alpha.0

## 4.1.14

### Patch Changes

- Updated dependencies [2ec4c4eb9]
  - @pnpm/lifecycle@8.2.0

## 4.1.13

### Patch Changes

- Updated dependencies [907c63a48]
- Updated dependencies [907c63a48]
  - @pnpm/link-bins@5.3.2
