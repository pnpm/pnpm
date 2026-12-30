# @pnpm/fs.find-packages

## 1000.0.26

### Patch Changes

- @pnpm/read-project-manifest@1001.2.8

## 1000.0.25

### Patch Changes

- Updated dependencies [14bceb1]
  - @pnpm/types@1001.3.1
  - @pnpm/read-project-manifest@1001.2.7

## 1000.0.24

### Patch Changes

- @pnpm/read-project-manifest@1001.2.6

## 1000.0.23

### Patch Changes

- @pnpm/read-project-manifest@1001.2.5

## 1000.0.22

### Patch Changes

- Updated dependencies [d75628a]
  - @pnpm/types@1001.3.0
  - @pnpm/read-project-manifest@1001.2.4

## 1000.0.21

### Patch Changes

- Updated dependencies [59a81aa]
  - @pnpm/types@1001.2.0
  - @pnpm/read-project-manifest@1001.2.3

## 1000.0.20

### Patch Changes

- Updated dependencies [9b05bdd]
  - @pnpm/types@1001.1.0
  - @pnpm/read-project-manifest@1001.2.2

## 1000.0.19

### Patch Changes

- Updated dependencies [2fc23e4]
- Updated dependencies [c206765]
  - @pnpm/read-project-manifest@1001.2.1
  - @pnpm/types@1001.0.1

## 1000.0.18

### Patch Changes

- Updated dependencies [5847af4]
- Updated dependencies [68ad086]
- Updated dependencies [5847af4]
  - @pnpm/types@1001.0.0
  - @pnpm/read-project-manifest@1001.2.0

## 1000.0.17

### Patch Changes

- Updated dependencies [7c1382f]
- Updated dependencies [dee39ec]
  - @pnpm/types@1000.9.0
  - @pnpm/read-project-manifest@1001.1.4

## 1000.0.16

### Patch Changes

- @pnpm/read-project-manifest@1001.1.3

## 1000.0.15

### Patch Changes

- @pnpm/read-project-manifest@1001.1.2

## 1000.0.14

### Patch Changes

- Updated dependencies [e792927]
  - @pnpm/types@1000.8.0
  - @pnpm/read-project-manifest@1001.1.1

## 1000.0.13

### Patch Changes

- Updated dependencies [d1edf73]
- Updated dependencies [86b33e9]
  - @pnpm/read-project-manifest@1001.1.0

## 1000.0.12

### Patch Changes

- Updated dependencies [1a07b8f]
- Updated dependencies [1a07b8f]
- Updated dependencies [1a07b8f]
  - @pnpm/types@1000.7.0
  - @pnpm/read-project-manifest@1001.0.0

## 1000.0.11

### Patch Changes

- c00360b: Update `@pnpm/util.lex-comparator` to v3.0.2.
- Updated dependencies [5ec7255]
  - @pnpm/types@1000.6.0
  - @pnpm/read-project-manifest@1000.0.11

## 1000.0.10

### Patch Changes

- Updated dependencies [5b73df1]
  - @pnpm/types@1000.5.0
  - @pnpm/read-project-manifest@1000.0.10

## 1000.0.9

### Patch Changes

- c85aaf8: Do not hang indefinitely, when there is a glob that starts with `!/` in `pnpm-workspace.yaml`. This fixes a regression introduced by [#9169](https://github.com/pnpm/pnpm/pull/9169).
- Updated dependencies [750ae7d]
  - @pnpm/types@1000.4.0
  - @pnpm/read-project-manifest@1000.0.9

## 1000.0.8

### Patch Changes

- Updated dependencies [5f7be64]
- Updated dependencies [5f7be64]
  - @pnpm/types@1000.3.0
  - @pnpm/read-project-manifest@1000.0.8

## 1000.0.7

### Patch Changes

- b8b0c68: `fast-glob` replace with `tinyglobby` to reduce the size of the pnpm CLI dependencies [#9169](https://github.com/pnpm/pnpm/pull/9169).
- Updated dependencies [a5e4965]
  - @pnpm/types@1000.2.1
  - @pnpm/read-project-manifest@1000.0.7

## 1000.0.6

### Patch Changes

- Updated dependencies [8fcc221]
  - @pnpm/types@1000.2.0
  - @pnpm/read-project-manifest@1000.0.6

## 1000.0.5

### Patch Changes

- Updated dependencies [1e229d7]
  - @pnpm/read-project-manifest@1000.0.5

## 1000.0.4

### Patch Changes

- Updated dependencies [b562deb]
  - @pnpm/types@1000.1.1
  - @pnpm/read-project-manifest@1000.0.4

## 1000.0.3

### Patch Changes

- Updated dependencies [e050221]
  - @pnpm/read-project-manifest@1000.0.3

## 1000.0.2

### Patch Changes

- Updated dependencies [9591a18]
  - @pnpm/types@1000.1.0
  - @pnpm/read-project-manifest@1000.0.2

## 1000.0.1

### Patch Changes

- @pnpm/read-project-manifest@1000.0.1

## 4.0.6

### Patch Changes

- @pnpm/read-project-manifest@6.0.10

## 4.0.5

### Patch Changes

- @pnpm/read-project-manifest@6.0.9

## 4.0.4

### Patch Changes

- Updated dependencies [d500d9f]
  - @pnpm/types@12.2.0
  - @pnpm/read-project-manifest@6.0.8

## 4.0.3

### Patch Changes

- Updated dependencies [7ee59a1]
  - @pnpm/types@12.1.0
  - @pnpm/read-project-manifest@6.0.7

## 4.0.2

### Patch Changes

- Updated dependencies [cb006df]
  - @pnpm/types@12.0.0
  - @pnpm/read-project-manifest@6.0.6

## 4.0.1

### Patch Changes

- Updated dependencies [0ef168b]
  - @pnpm/types@11.1.0
  - @pnpm/read-project-manifest@6.0.5

## 4.0.0

### Major Changes

- dd00eeb: Renamed dir to rootDir in the Project object.

### Patch Changes

- Updated dependencies [dd00eeb]
- Updated dependencies
  - @pnpm/types@11.0.0
  - @pnpm/read-project-manifest@6.0.4

## 3.0.3

### Patch Changes

- 13e55b2: If install is performed on a subset of workspace projects, always create an up-to-date lockfile first. So, a partial install can be performed only on a fully resolved (non-partial) lockfile [#8165](https://github.com/pnpm/pnpm/issues/8165).
- Updated dependencies [13e55b2]
  - @pnpm/types@10.1.1
  - @pnpm/read-project-manifest@6.0.3

## 3.0.2

### Patch Changes

- Updated dependencies [45f4262]
  - @pnpm/types@10.1.0
  - @pnpm/read-project-manifest@6.0.2

## 3.0.1

### Patch Changes

- @pnpm/read-project-manifest@6.0.1

## 3.0.0

### Major Changes

- 43cdd87: Node.js v16 support dropped. Use at least Node.js v18.12.

### Patch Changes

- Updated dependencies [7733f3a]
- Updated dependencies [43cdd87]
- Updated dependencies [730929e]
  - @pnpm/types@10.0.0
  - @pnpm/read-project-manifest@6.0.0

## 2.0.10

### Patch Changes

- Updated dependencies [4d34684f1]
  - @pnpm/types@9.4.2
  - @pnpm/read-project-manifest@5.0.10

## 2.0.9

### Patch Changes

- Updated dependencies
  - @pnpm/types@9.4.1
  - @pnpm/read-project-manifest@5.0.9

## 2.0.8

### Patch Changes

- Updated dependencies [43ce9e4a6]
  - @pnpm/types@9.4.0
  - @pnpm/read-project-manifest@5.0.8

## 2.0.7

### Patch Changes

- Updated dependencies [d774a3196]
  - @pnpm/types@9.3.0
  - @pnpm/read-project-manifest@5.0.7

## 2.0.6

### Patch Changes

- @pnpm/read-project-manifest@5.0.6

## 2.0.5

### Patch Changes

- e9aa6f682: Apply fixes from @typescript-eslint v6 for nullish coalescing and optional chains. No behavior changes are expected with this change.
  - @pnpm/read-project-manifest@5.0.5

## 2.0.4

### Patch Changes

- Updated dependencies [aa2ae8fe2]
  - @pnpm/types@9.2.0
  - @pnpm/read-project-manifest@5.0.4

## 2.0.3

### Patch Changes

- Updated dependencies [b4892acc5]
  - @pnpm/read-project-manifest@5.0.3

## 2.0.2

### Patch Changes

- @pnpm/read-project-manifest@5.0.2
