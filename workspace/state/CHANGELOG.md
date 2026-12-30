# @pnpm/workspace.state

## 1002.1.15

### Patch Changes

- 8178e00: Fixed `pnpm run` sometimes failing with "Unexpected end of JSON input" when several pnpm processes run in the same workspace at the same time.
- Updated dependencies [76ad9e4]
  - @pnpm/config@1004.11.9

## 1002.1.14

### Patch Changes

- Updated dependencies [d5933c6]
  - @pnpm/config@1004.11.8

## 1002.1.13

### Patch Changes

- Updated dependencies [e7888e5]
  - @pnpm/config@1004.11.7

## 1002.1.12

### Patch Changes

- Updated dependencies [36928be]
  - @pnpm/config@1004.11.6

## 1002.1.11

### Patch Changes

- Updated dependencies [217fbe0]
  - @pnpm/config@1004.11.5

## 1002.1.10

### Patch Changes

- Updated dependencies [598ea3f]
- Updated dependencies [f85557b]
  - @pnpm/config@1004.11.4

## 1002.1.9

### Patch Changes

- Updated dependencies [c452019]
- Updated dependencies [c452019]
- Updated dependencies [14bceb1]
  - @pnpm/config@1004.11.3
  - @pnpm/types@1001.3.1

## 1002.1.8

### Patch Changes

- Updated dependencies [99cdedc]
  - @pnpm/config@1004.11.2

## 1002.1.7

### Patch Changes

- @pnpm/config@1004.11.1

## 1002.1.6

### Patch Changes

- Updated dependencies [28204a4]
  - @pnpm/config@1004.11.0

## 1002.1.5

### Patch Changes

- Updated dependencies [5163697]
  - @pnpm/config@1004.10.4

## 1002.1.4

### Patch Changes

- 8da4281: Fixed `optimisticRepeatInstall` skipping install when `overrides`, `packageExtensions`, `ignoredOptionalDependencies`, `patchedDependencies`, or `peersSuffixMaxLength` changed.
- Updated dependencies [6eedf82]
  - @pnpm/config@1004.10.3

## 1002.1.3

### Patch Changes

- @pnpm/config@1004.10.2

## 1002.1.2

### Patch Changes

- Updated dependencies [595cd41]
  - @pnpm/config@1004.10.1

## 1002.1.1

### Patch Changes

- Updated dependencies [7d8be9f]
- Updated dependencies [7f18264]
- Updated dependencies [a57ba4e]
  - @pnpm/config@1004.10.0

## 1002.1.0

### Minor Changes

- d75628a: Fixed installation of config dependencies from private registries.

  Added support for object type in `configDependencies` when the tarball URL returned from package metadata differs from the computed URL [#10431](https://github.com/pnpm/pnpm/pull/10431).

### Patch Changes

- Updated dependencies [d75628a]
  - @pnpm/types@1001.3.0
  - @pnpm/config@1004.9.2

## 1002.0.17

### Patch Changes

- Updated dependencies [f022a1b]
  - @pnpm/config@1004.9.1

## 1002.0.16

### Patch Changes

- Updated dependencies [3f2c5f4]
- Updated dependencies [99e1ada]
  - @pnpm/config@1004.9.0

## 1002.0.15

### Patch Changes

- @pnpm/config@1004.8.1

## 1002.0.14

### Patch Changes

- Updated dependencies [73cc635]
- Updated dependencies [59a81aa]
  - @pnpm/config@1004.8.0
  - @pnpm/types@1001.2.0

## 1002.0.13

### Patch Changes

- Updated dependencies [9b05bdd]
  - @pnpm/types@1001.1.0
  - @pnpm/config@1004.7.1

## 1002.0.12

### Patch Changes

- Updated dependencies [b0ec709]
  - @pnpm/config@1004.7.0

## 1002.0.11

### Patch Changes

- Updated dependencies [615c066]
  - @pnpm/config@1004.6.2

## 1002.0.10

### Patch Changes

- Updated dependencies [c206765]
  - @pnpm/types@1001.0.1
  - @pnpm/config@1004.6.1

## 1002.0.9

### Patch Changes

- Updated dependencies [93d4954]
  - @pnpm/config@1004.6.0

## 1002.0.8

### Patch Changes

- Updated dependencies [5847af4]
- Updated dependencies [7b19077]
- Updated dependencies [68ad086]
- Updated dependencies [5847af4]
- Updated dependencies [36eb104]
  - @pnpm/types@1001.0.0
  - @pnpm/config@1004.5.0

## 1002.0.7

### Patch Changes

- Updated dependencies [7c1382f]
- Updated dependencies [dee39ec]
  - @pnpm/types@1000.9.0
  - @pnpm/config@1004.4.2

## 1002.0.6

### Patch Changes

- Updated dependencies [9865167]
  - @pnpm/config@1004.4.1

## 1002.0.5

### Patch Changes

- Updated dependencies [fb4da0c]
  - @pnpm/config@1004.4.0

## 1002.0.4

### Patch Changes

- @pnpm/config@1004.3.1

## 1002.0.3

### Patch Changes

- Updated dependencies [38e2599]
- Updated dependencies [e792927]
  - @pnpm/config@1004.3.0
  - @pnpm/types@1000.8.0

## 1002.0.2

### Patch Changes

- @pnpm/config@1004.2.1

## 1002.0.1

### Patch Changes

- Updated dependencies [1a07b8f]
- Updated dependencies [6f7ac0f]
  - @pnpm/types@1000.7.0
  - @pnpm/config@1004.2.0

## 1002.0.0

### Major Changes

- cf630a8: Added the possibility to load multiple pnpmfiles. The `pnpmfile` setting can now accept a list of pnpmfile locations [#9702](https://github.com/pnpm/pnpm/pull/9702).

### Patch Changes

- Updated dependencies [623da6f]
- Updated dependencies [cf630a8]
  - @pnpm/config@1004.1.0

## 1001.1.22

### Patch Changes

- Updated dependencies [b217bbb]
- Updated dependencies [b0ead51]
- Updated dependencies [c8341cc]
- Updated dependencies [b0ead51]
- Updated dependencies [046af72]
  - @pnpm/config@1004.0.0

## 1001.1.21

### Patch Changes

- Updated dependencies [8d175c0]
  - @pnpm/config@1003.1.1

## 1001.1.20

### Patch Changes

- 09cf46f: Update `@pnpm/logger` in peer dependencies.
- Updated dependencies [b282bd1]
- Updated dependencies [fdb1d98]
- Updated dependencies [e4af08c]
- Updated dependencies [09cf46f]
- Updated dependencies [36d1448]
- Updated dependencies [9362b5f]
- Updated dependencies [5ec7255]
- Updated dependencies [6cf010c]
  - @pnpm/config@1003.1.0
  - @pnpm/types@1000.6.0

## 1001.1.19

### Patch Changes

- @pnpm/config@1003.0.1

## 1001.1.18

### Patch Changes

- Updated dependencies [56bb69b]
- Updated dependencies [8a9f3a4]
- Updated dependencies [9c3dd03]
- Updated dependencies [5b73df1]
  - @pnpm/config@1003.0.0
  - @pnpm/logger@1001.0.0
  - @pnpm/types@1000.5.0

## 1001.1.17

### Patch Changes

- @pnpm/config@1002.7.2

## 1001.1.16

### Patch Changes

- Updated dependencies [750ae7d]
- Updated dependencies [5679712]
- Updated dependencies [01f2bcf]
  - @pnpm/types@1000.4.0
  - @pnpm/config@1002.7.1

## 1001.1.15

### Patch Changes

- Updated dependencies [e57f1df]
  - @pnpm/config@1002.7.0

## 1001.1.14

### Patch Changes

- Updated dependencies [9bcca9f]
- Updated dependencies [5b35dff]
- Updated dependencies [9bcca9f]
- Updated dependencies [5f7be64]
- Updated dependencies [5f7be64]
  - @pnpm/config@1002.6.0
  - @pnpm/types@1000.3.0

## 1001.1.13

### Patch Changes

- Updated dependencies [936430a]
  - @pnpm/config@1002.5.4

## 1001.1.12

### Patch Changes

- 9904675: `@pnpm/logger` should be a peer dependency.

## 1001.1.11

### Patch Changes

- Updated dependencies [6e4459c]
  - @pnpm/config@1002.5.3

## 1001.1.10

### Patch Changes

- @pnpm/config@1002.5.2

## 1001.1.9

### Patch Changes

- Updated dependencies [c3aa4d8]
  - @pnpm/config@1002.5.1

## 1001.1.8

### Patch Changes

- Updated dependencies [a5e4965]
- Updated dependencies [d965748]
  - @pnpm/types@1000.2.1
  - @pnpm/config@1002.5.0

## 1001.1.7

### Patch Changes

- Updated dependencies [1c2eb8c]
  - @pnpm/config@1002.4.1

## 1001.1.6

### Patch Changes

- Updated dependencies [8fcc221]
- Updated dependencies [e32b1a2]
- Updated dependencies [8fcc221]
  - @pnpm/config@1002.4.0
  - @pnpm/types@1000.2.0

## 1001.1.5

### Patch Changes

- Updated dependencies [fee898f]
  - @pnpm/config@1002.3.1

## 1001.1.4

### Patch Changes

- Updated dependencies [f6006f2]
  - @pnpm/config@1002.3.0

## 1001.1.3

### Patch Changes

- @pnpm/config@1002.2.1

## 1001.1.2

### Patch Changes

- Updated dependencies [b562deb]
- Updated dependencies [f3ffaed]
- Updated dependencies [c96eb2b]
  - @pnpm/types@1000.1.1
  - @pnpm/config@1002.2.0

## 1001.1.1

### Patch Changes

- @pnpm/config@1002.1.2

## 1001.1.0

### Minor Changes

- 9591a18: Added support for a new type of dependencies called "configurational dependencies". These dependencies are installed before all the other types of dependencies (before "dependencies", "devDependencies", "optionalDependencies").

  Configurational dependencies cannot have dependencies of their own or lifecycle scripts. They should be added using exact version and the integrity checksum. Example:

  ```json
  {
    "pnpm": {
      "configDependencies": {
        "my-configs": "1.0.0+sha512-30iZtAPgz+LTIYoeivqYo853f02jBYSd5uGnGpkFV0M3xOt9aN73erkgYAmZU43x4VfqcnLxW9Kpg3R5LC4YYw=="
      }
    }
  }
  ```

  Related RFC: [#8](https://github.com/pnpm/rfcs/pull/8).
  Related PR: [#8915](https://github.com/pnpm/pnpm/pull/8915).

### Patch Changes

- Updated dependencies [9591a18]
- Updated dependencies [1f5169f]
  - @pnpm/types@1000.1.0
  - @pnpm/config@1002.1.1

## 1001.0.2

### Patch Changes

- Updated dependencies [f90a94b]
- Updated dependencies [f891288]
  - @pnpm/config@1002.1.0

## 1001.0.1

### Patch Changes

- Updated dependencies [878ea8c]
  - @pnpm/config@1002.0.0

## 1001.0.0

### Major Changes

- d47c426: On repeat install perform a fast check if `node_modules` is up to date [#8838](https://github.com/pnpm/pnpm/pull/8838).

### Patch Changes

- Updated dependencies [ac5b9d8]
- Updated dependencies [6483b64]
  - @pnpm/config@1001.0.0

## 1.0.0

### Major Changes

- 19d5b51: Initial Release
