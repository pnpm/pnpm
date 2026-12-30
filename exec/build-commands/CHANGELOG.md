# @pnpm/exec.build-commands

## 1002.1.13

### Patch Changes

- Updated dependencies [76ad9e4]
- Updated dependencies [0388517]
  - @pnpm/config@1004.11.9
  - @pnpm/plugin-commands-rebuild@1008.0.24
  - @pnpm/builder.policy@1000.1.4
  - @pnpm/config.config-writer@1000.1.6

## 1002.1.12

### Patch Changes

- Updated dependencies [d5933c6]
  - @pnpm/config@1004.11.8
  - @pnpm/plugin-commands-rebuild@1008.0.23

## 1002.1.11

### Patch Changes

- @pnpm/plugin-commands-rebuild@1008.0.22

## 1002.1.10

### Patch Changes

- Updated dependencies [e7888e5]
  - @pnpm/config@1004.11.7
  - @pnpm/plugin-commands-rebuild@1008.0.21

## 1002.1.9

### Patch Changes

- Updated dependencies [36928be]
  - @pnpm/config@1004.11.6
  - @pnpm/plugin-commands-rebuild@1008.0.20

## 1002.1.8

### Patch Changes

- Updated dependencies [217fbe0]
  - @pnpm/config@1004.11.5
  - @pnpm/plugin-commands-rebuild@1008.0.19

## 1002.1.7

### Patch Changes

- Updated dependencies [598ea3f]
- Updated dependencies [f85557b]
  - @pnpm/config@1004.11.4
  - @pnpm/plugin-commands-rebuild@1008.0.18

## 1002.1.6

### Patch Changes

- 14bceb1: Require trusted package identity before package-name `onlyBuiltDependencies` (and `allowBuilds`) entries can approve lifecycle scripts for git, git-hosted tarball, direct tarball, and local directory artifacts. To approve one of those artifacts explicitly, use its peer-suffix-free lockfile depPath as the key. Lockfile entries are now rejected when a registry-style dependency path (`name@semver`) is backed by a git, directory, or git-hosted tarball resolution (`ERR_PNPM_RESOLUTION_SHAPE_MISMATCH`), so the dependency path is a reliable artifact identity by the time scripts can run.
- Updated dependencies [c452019]
- Updated dependencies [c452019]
- Updated dependencies [14bceb1]
  - @pnpm/config@1004.11.3
  - @pnpm/builder.policy@1000.1.3
  - @pnpm/plugin-commands-rebuild@1008.0.17
  - @pnpm/config.config-writer@1000.1.5
  - @pnpm/modules-yaml@1002.0.2

## 1002.1.5

### Patch Changes

- @pnpm/plugin-commands-rebuild@1008.0.16

## 1002.1.4

### Patch Changes

- Updated dependencies [99cdedc]
  - @pnpm/config@1004.11.2
  - @pnpm/plugin-commands-rebuild@1008.0.15

## 1002.1.3

### Patch Changes

- Updated dependencies [edbe2a7]
  - @pnpm/plugin-commands-rebuild@1008.0.14
  - @pnpm/config@1004.11.1
  - @pnpm/config.config-writer@1000.1.4

## 1002.1.2

### Patch Changes

- Updated dependencies [28204a4]
  - @pnpm/config@1004.11.0
  - @pnpm/plugin-commands-rebuild@1008.0.13
  - @pnpm/config.config-writer@1000.1.3

## 1002.1.1

### Patch Changes

- Updated dependencies [5163697]
  - @pnpm/config@1004.10.4
  - @pnpm/plugin-commands-rebuild@1008.0.12

## 1002.1.0

### Minor Changes

- 39aa198: Added `--all` flag to `pnpm approve-builds` that approves all pending builds without interactive prompts [#10136](https://github.com/pnpm/pnpm/issues/10136).

## 1002.0.14

### Patch Changes

- Updated dependencies [6eedf82]
  - @pnpm/config@1004.10.3
  - @pnpm/plugin-commands-rebuild@1008.0.11
  - @pnpm/config.config-writer@1000.1.2

## 1002.0.13

### Patch Changes

- @pnpm/plugin-commands-rebuild@1008.0.10

## 1002.0.12

### Patch Changes

- @pnpm/modules-yaml@1002.0.1
- @pnpm/dependency-path@1001.1.10
- @pnpm/plugin-commands-rebuild@1008.0.9
- @pnpm/config@1004.10.2
- @pnpm/config.config-writer@1000.1.1

## 1002.0.11

### Patch Changes

- @pnpm/plugin-commands-rebuild@1008.0.8

## 1002.0.10

### Patch Changes

- @pnpm/plugin-commands-rebuild@1008.0.7

## 1002.0.9

### Patch Changes

- Updated dependencies [595cd41]
  - @pnpm/config@1004.10.1
  - @pnpm/plugin-commands-rebuild@1008.0.6

## 1002.0.8

### Patch Changes

- Updated dependencies [9821d2d]
- Updated dependencies [4471eb8]
- Updated dependencies [7d8be9f]
- Updated dependencies [7f18264]
- Updated dependencies [9821d2d]
- Updated dependencies [a57ba4e]
  - @pnpm/modules-yaml@1002.0.0
  - @pnpm/config.config-writer@1000.1.0
  - @pnpm/config@1004.10.0
  - @pnpm/plugin-commands-rebuild@1008.0.5

## 1002.0.7

### Patch Changes

- @pnpm/plugin-commands-rebuild@1008.0.4
- @pnpm/config@1004.9.2

## 1002.0.6

### Patch Changes

- @pnpm/config@1004.9.2
- @pnpm/config.config-writer@1000.0.21
- @pnpm/plugin-commands-rebuild@1008.0.3
- @pnpm/dependency-path@1001.1.9
- @pnpm/modules-yaml@1001.0.2

## 1002.0.5

### Patch Changes

- Updated dependencies [f022a1b]
  - @pnpm/config@1004.9.1
  - @pnpm/plugin-commands-rebuild@1008.0.2

## 1002.0.4

### Patch Changes

- Updated dependencies [3f2c5f4]
- Updated dependencies [99e1ada]
  - @pnpm/config@1004.9.0
  - @pnpm/plugin-commands-rebuild@1008.0.1
  - @pnpm/config.config-writer@1000.0.20

## 1002.0.3

### Patch Changes

- @pnpm/plugin-commands-rebuild@1008.0.0
- @pnpm/config@1004.8.1

## 1002.0.2

### Patch Changes

- @pnpm/plugin-commands-rebuild@1007.0.1

## 1002.0.1

### Patch Changes

- Updated dependencies [73cc635]
- Updated dependencies [59a81aa]
  - @pnpm/config@1004.8.0
  - @pnpm/plugin-commands-rebuild@1007.0.0
  - @pnpm/config.config-writer@1000.0.19
  - @pnpm/dependency-path@1001.1.8
  - @pnpm/modules-yaml@1001.0.1

## 1002.0.0

### Major Changes

- 9b05bdd: `ignoreBuilds` is now a set of DepPath.

### Patch Changes

- Updated dependencies [9b05bdd]
  - @pnpm/plugin-commands-rebuild@1006.0.0
  - @pnpm/modules-yaml@1001.0.0
  - @pnpm/config@1004.7.1
  - @pnpm/config.config-writer@1000.0.18
  - @pnpm/dependency-path@1001.1.7

## 1001.0.38

### Patch Changes

- Updated dependencies [b0ec709]
- Updated dependencies [033a256]
  - @pnpm/config@1004.7.0
  - @pnpm/plugin-commands-rebuild@1005.0.1

## 1001.0.37

### Patch Changes

- Updated dependencies [615c066]
  - @pnpm/config@1004.6.2
  - @pnpm/plugin-commands-rebuild@1005.0.0

## 1001.0.36

### Patch Changes

- @pnpm/config@1004.6.1
- @pnpm/config.config-writer@1000.0.17
- @pnpm/plugin-commands-rebuild@1004.0.4
- @pnpm/modules-yaml@1000.3.8

## 1001.0.35

### Patch Changes

- Updated dependencies [93d4954]
  - @pnpm/config@1004.6.0
  - @pnpm/plugin-commands-rebuild@1004.0.3
  - @pnpm/config.config-writer@1000.0.16

## 1001.0.34

### Patch Changes

- Updated dependencies [7b19077]
- Updated dependencies [68ad086]
- Updated dependencies [36eb104]
  - @pnpm/config@1004.5.0
  - @pnpm/config.config-writer@1000.0.15
  - @pnpm/plugin-commands-rebuild@1004.0.2
  - @pnpm/modules-yaml@1000.3.7

## 1001.0.33

### Patch Changes

- @pnpm/plugin-commands-rebuild@1004.0.1

## 1001.0.32

### Patch Changes

- Updated dependencies [dee39ec]
  - @pnpm/plugin-commands-rebuild@1004.0.0
  - @pnpm/config@1004.4.2
  - @pnpm/config.config-writer@1000.0.14
  - @pnpm/modules-yaml@1000.3.6

## 1001.0.31

### Patch Changes

- Updated dependencies [9865167]
  - @pnpm/config@1004.4.1
  - @pnpm/plugin-commands-rebuild@1003.0.1

## 1001.0.30

### Patch Changes

- @pnpm/plugin-commands-rebuild@1003.0.0

## 1001.0.29

### Patch Changes

- Updated dependencies [fb4da0c]
  - @pnpm/config@1004.4.0
  - @pnpm/plugin-commands-rebuild@1002.0.29
  - @pnpm/config.config-writer@1000.0.13

## 1001.0.28

### Patch Changes

- @pnpm/plugin-commands-rebuild@1002.0.28

## 1001.0.27

### Patch Changes

- @pnpm/plugin-commands-rebuild@1002.0.27

## 1001.0.26

### Patch Changes

- @pnpm/config@1004.3.1
- @pnpm/plugin-commands-rebuild@1002.0.26
- @pnpm/config.config-writer@1000.0.12

## 1001.0.25

### Patch Changes

- Updated dependencies [38e2599]
- Updated dependencies [e792927]
  - @pnpm/config@1004.3.0
  - @pnpm/plugin-commands-rebuild@1002.0.25
  - @pnpm/config.config-writer@1000.0.11
  - @pnpm/modules-yaml@1000.3.5

## 1001.0.24

### Patch Changes

- @pnpm/plugin-commands-rebuild@1002.0.24

## 1001.0.23

### Patch Changes

- @pnpm/config.config-writer@1000.0.10
- @pnpm/plugin-commands-rebuild@1002.0.23

## 1001.0.22

### Patch Changes

- Updated dependencies [2b0d35f]
  - @pnpm/plugin-commands-rebuild@1002.0.22

## 1001.0.21

### Patch Changes

- Updated dependencies [0b6264e]
  - @pnpm/plugin-commands-rebuild@1002.0.21
  - @pnpm/config@1004.2.1
  - @pnpm/config.config-writer@1000.0.9

## 1001.0.20

### Patch Changes

- Updated dependencies [15ba5ab]
- Updated dependencies [6f7ac0f]
  - @pnpm/plugin-commands-rebuild@1002.0.20
  - @pnpm/config@1004.2.0
  - @pnpm/config.config-writer@1000.0.8
  - @pnpm/modules-yaml@1000.3.4

## 1001.0.19

### Patch Changes

- @pnpm/plugin-commands-rebuild@1002.0.19

## 1001.0.18

### Patch Changes

- Updated dependencies [623da6f]
- Updated dependencies [cf630a8]
- Updated dependencies [ab155a5]
  - @pnpm/config@1004.1.0
  - @pnpm/plugin-commands-rebuild@1002.0.18
  - @pnpm/config.config-writer@1000.0.7

## 1001.0.17

### Patch Changes

- @pnpm/plugin-commands-rebuild@1002.0.17

## 1001.0.16

### Patch Changes

- Updated dependencies [b217bbb]
- Updated dependencies [b0ead51]
- Updated dependencies [c8341cc]
- Updated dependencies [b0ead51]
- Updated dependencies [046af72]
  - @pnpm/config@1004.0.0
  - @pnpm/plugin-commands-rebuild@1002.0.16
  - @pnpm/config.config-writer@1000.0.6

## 1001.0.15

### Patch Changes

- Updated dependencies [8d175c0]
  - @pnpm/config@1003.1.1
  - @pnpm/plugin-commands-rebuild@1002.0.15

## 1001.0.14

### Patch Changes

- 09cf46f: Update `@pnpm/logger` in peer dependencies.
- c00360b: Update `@pnpm/util.lex-comparator` to v3.0.2.
- Updated dependencies [b282bd1]
- Updated dependencies [fdb1d98]
- Updated dependencies [e4af08c]
- Updated dependencies [09cf46f]
- Updated dependencies [36d1448]
- Updated dependencies [9362b5f]
- Updated dependencies [6cf010c]
  - @pnpm/config@1003.1.0
  - @pnpm/plugin-commands-rebuild@1002.0.14
  - @pnpm/config.config-writer@1000.0.5
  - @pnpm/modules-yaml@1000.3.3

## 1001.0.13

### Patch Changes

- @pnpm/plugin-commands-rebuild@1002.0.13
- @pnpm/config.config-writer@1000.0.4
- @pnpm/config@1003.0.1

## 1001.0.12

### Patch Changes

- Updated dependencies [56bb69b]
- Updated dependencies [8a9f3a4]
- Updated dependencies [9c3dd03]
  - @pnpm/config@1003.0.0
  - @pnpm/logger@1001.0.0
  - @pnpm/plugin-commands-rebuild@1002.0.12
  - @pnpm/config.config-writer@1000.0.3
  - @pnpm/modules-yaml@1000.3.2

## 1001.0.11

### Patch Changes

- Updated dependencies [17b7e9f]
  - @pnpm/config.config-writer@1000.0.2
  - @pnpm/plugin-commands-rebuild@1002.0.11
  - @pnpm/config@1002.7.2

## 1001.0.10

### Patch Changes

- Updated dependencies [5679712]
- Updated dependencies [01f2bcf]
  - @pnpm/config@1002.7.1
  - @pnpm/config.config-writer@1000.0.1
  - @pnpm/plugin-commands-rebuild@1002.0.10
  - @pnpm/modules-yaml@1000.3.1

## 1001.0.9

### Patch Changes

- Updated dependencies [e57f1df]
  - @pnpm/config@1002.7.0
  - @pnpm/plugin-commands-rebuild@1002.0.9

## 1001.0.8

### Patch Changes

- Updated dependencies [9bcca9f]
- Updated dependencies [5b35dff]
- Updated dependencies [a2903a0]
- Updated dependencies [9bcca9f]
- Updated dependencies [5f7be64]
- Updated dependencies [5a9e34f]
- Updated dependencies [64f6b4f]
- Updated dependencies [5f7be64]
  - @pnpm/config@1002.6.0
  - @pnpm/plugin-commands-rebuild@1002.0.8
  - @pnpm/config.config-writer@1000.0.0
  - @pnpm/modules-yaml@1000.3.0

## 1001.0.7

### Patch Changes

- d612dcf: Remove warnings after having explicitly approved no builds [#9296](https://github.com/pnpm/pnpm/issues/9296).
- Updated dependencies [d612dcf]
- Updated dependencies [936430a]
- Updated dependencies [d612dcf]
  - @pnpm/modules-yaml@1000.2.0
  - @pnpm/config@1002.5.4
  - @pnpm/plugin-commands-rebuild@1002.0.7

## 1001.0.6

### Patch Changes

- @pnpm/plugin-commands-rebuild@1002.0.6

## 1001.0.5

### Patch Changes

- Updated dependencies [6e4459c]
  - @pnpm/config@1002.5.3
  - @pnpm/plugin-commands-rebuild@1002.0.5

## 1001.0.4

### Patch Changes

- @pnpm/plugin-commands-rebuild@1002.0.4
- @pnpm/config@1002.5.2

## 1001.0.3

### Patch Changes

- 1e6ae3e: When executing the `approve-builds` command, if package.json contains `onlyBuiltDependencies` or `ignoredBuiltDependencies`, the selected dependency package will continue to be written into `package.json`.
- Updated dependencies [c3aa4d8]
  - @pnpm/config@1002.5.1
  - @pnpm/plugin-commands-rebuild@1002.0.3

## 1001.0.2

### Patch Changes

- 8b3cfe2: fix: don't abort approve-builds command or err when manifest doesn't exist [#9198](https://github.com/pnpm/pnpm/pull/9198)
- Updated dependencies [d965748]
  - @pnpm/config@1002.5.0
  - @pnpm/plugin-commands-rebuild@1002.0.2
  - @pnpm/modules-yaml@1000.1.4
  - @pnpm/read-project-manifest@1000.0.7
  - @pnpm/workspace.manifest-writer@1000.0.2

## 1001.0.1

### Patch Changes

- Updated dependencies [23754c7]
- Updated dependencies [1c2eb8c]
  - @pnpm/workspace.manifest-writer@1000.0.1
  - @pnpm/config@1002.4.1
  - @pnpm/plugin-commands-rebuild@1002.0.1

## 1001.0.0

### Major Changes

- 8fcc221: Read `onlyBuiltDependencies` and `ignoredBuiltDependencies` from `options`.

### Patch Changes

- Updated dependencies [8fcc221]
- Updated dependencies [8fcc221]
- Updated dependencies [8fcc221]
- Updated dependencies [e32b1a2]
- Updated dependencies [8fcc221]
  - @pnpm/workspace.manifest-writer@1000.0.0
  - @pnpm/config@1002.4.0
  - @pnpm/plugin-commands-rebuild@1002.0.0
  - @pnpm/modules-yaml@1000.1.3
  - @pnpm/read-project-manifest@1000.0.6

## 1000.1.1

### Patch Changes

- 546ab37: Throws an error when the value provided by the `--allow-build` option overlaps with the `pnpm.ignoredBuildDependencies` list [#9105](https://github.com/pnpm/pnpm/pull/9105).
- Updated dependencies [fee898f]
  - @pnpm/config@1002.3.1
  - @pnpm/plugin-commands-rebuild@1001.1.8

## 1000.1.0

### Minor Changes

- 4aa6d45: `pnpm approve-builds --global` works now for allowing dependencies of globally installed packages to run postinstall scripts.

### Patch Changes

- @pnpm/plugin-commands-rebuild@1001.1.7

## 1000.0.3

### Patch Changes

- Updated dependencies [f6006f2]
  - @pnpm/config@1002.3.0
  - @pnpm/plugin-commands-rebuild@1001.1.6

## 1000.0.2

### Patch Changes

- afbb654: `pnpm approve-builds` should work, when executed from a subdirectory of a workspace [#9042](https://github.com/pnpm/pnpm/issues/9042).

## 1000.0.1

### Patch Changes

- 5d7192c: `approve-builds` command gets the auto-ignore build list and exits early when it is an empty array [#9024](https://github.com/pnpm/pnpm/pull/9024).
- a2a4509: Sort the package names in the "pnpm.onlyBuiltDependencies" list saved by `pnpm approve-builds`.
- Updated dependencies [1e229d7]
  - @pnpm/read-project-manifest@1000.0.5
  - @pnpm/plugin-commands-rebuild@1001.1.5
  - @pnpm/config@1002.2.1

## 1000.0.0

### Major Changes

- 961dc5d: Added a new command for printing the list of dependencies with ignored build scripts: `pnpm ignored-builds` [#8963](https://github.com/pnpm/pnpm/pull/8963).
- 961dc5d: Added a new command for approving dependencies for running scripts during installation: `pnpm approve-builds` [#8963](https://github.com/pnpm/pnpm/pull/8963).

### Patch Changes

- Updated dependencies [f3ffaed]
- Updated dependencies [c96eb2b]
  - @pnpm/config@1002.2.0
  - @pnpm/plugin-commands-rebuild@1001.1.4
  - @pnpm/modules-yaml@1000.1.2
  - @pnpm/read-project-manifest@1000.0.4
