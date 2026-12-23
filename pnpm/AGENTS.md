# AGENTS.md (pacquet)

Guidance for AI coding agents working in `pnpm/`.

**Read [`../AGENTS.md`](../AGENTS.md) first.** It covers the conventions that apply across the whole monorepo — GitHub PR workflow, signing agent-authored content, conventional commit messages, code-reuse philosophy, "never ignore test failures," and the PR-conflict resolution script. This file specializes those rules for pacquet's Rust code and adds pacquet-only ones.

## What this project is

`pacquet` is the newest pnpm major, implemented in Rust.

## Working rules

1. **Log emissions are observable behavior.** When a change touches a
   function that fires `pnpm:<channel>` events through the reporter, keep the
   payload and ordering in the NDJSON wire format. See
   [Reporter / log events](./CODE_STYLE_GUIDE.md#reporter--log-events)
   in the style guide for the convention (channel mapping, threading
   `R: Reporter`, emit-site placement, recording-fake tests).
2. **Prefer real fixtures; reach for the dependency-injection seam
   only when they can't cover the branch.** Most happy paths and
   error paths should be tested with a `tempfile::TempDir`, the
   mocked registry, or an integration test that spawns the actual
   binary. Use the DI seam — a capability trait on the `Host`
   provider, threaded as `Sys: <Bounds>` — only for branches a real
   fixture can't reach portably: filesystem error kinds
   (`PermissionDenied`, `ENOSPC`, and so on), deterministic time, shared
   process-global state a test would otherwise mutate
   (`env::set_var`, `set_current_dir`, the umask, and so on), or the
   external-service happy paths in features like `pnpm login` (2FA)
   and `pnpm publish` (OIDC / provenance) when those land. See
   [Dependency injection for tests](./CODE_STYLE_GUIDE.md#dependency-injection-for-tests)
   in the style guide for the gating rule, the names (`Sys`, `Host`,
   `Fs*`, `Clock`, `EnvVar`, and so on), the eight principles, and the
   `modules-yaml` worked example.

If the intended behavior is unclear or looks wrong, stop and ask the user
rather than guessing.

## Modeling branded string types

Domain string types (for example, package names, package IDs, and specifiers)
must be modeled as distinct Rust types rather than plain `String` or `&str`, so
mixing up slots is a compile-time error and validation invariants are enforced
at construction.

1. **Declare a newtype wrapper.** Do not collapse domain strings into plain
   `String` or `&str`. Give each distinct concept its own struct.
2. **Validate at construction.** When a type has format or domain invariants,
   construct only via `TryFrom<String>` and/or `FromStr`. Do not provide an
   infallible public constructor that takes an arbitrary string.
3. **Unvalidated type-safety wrappers.** When a type exists purely to keep the
   type system from confusing one string slot with another and has no runtime
   validation, expose an infallible `From<String>` (and `From<&str>` when
   convenient).
4. **Use `from_str_unchecked` only as an escape hatch.** When already-validated
   or trusted inputs need to bypass re-validation, add a `from_str_unchecked`
   constructor while keeping the validating constructor as the default.
5. **Preserve validation across serde boundaries.** If a newtype crosses a
   JSON, YAML, or INI boundary (manifest files, lockfiles, state files,
   config files, and similar), wire it into serde so validation survives
   deserialization:
   - `#[serde(try_from = "String")]` for deserialization.
   - `#[serde(into = "String")]` for serialization.
   Use both when the type is round-tripped.
6. **Derive simple conversions with `derive_more`.** When the conversion
   impls above are mechanical (a one-liner that wraps or unwraps the inner
   field), use `#[derive(derive_more::From)]` and `#[derive(derive_more::Into)]`
   rather than handwriting an `impl` block. Fall back to a manual `impl` only
   when the conversion needs custom logic, such as validation or normalization.
   `derive_more` is already a workspace dependency.
7. **Closed string sets become `enum`s.** When the set of valid string values
   is closed (for example, `'auto' | 'always' | 'never'`), model it as a Rust
   `enum`, not a newtype wrapper.

## Follow the project guides

1. Follow the contributing guide in [`CONTRIBUTING.md`](./CONTRIBUTING.md), and **ALWAYS** double-check before committing. It covers commit message format, writing style, setup, and the automated checks to run before committing.
2. Follow the code style guide in [`CODE_STYLE_GUIDE.md`](./CODE_STYLE_GUIDE.md), and **ALWAYS** double-check before committing. It covers code-level conventions not enforced by tooling: imports, modules, naming, ownership and borrowing, parameter type selection, trait bounds, pattern matching, `pipe-trait`, error handling, test layout, logging during tests, and cloning of `Arc` and `Rc`.

## Repo layout (inside `pnpm/`)

- `crates/` — library and binary crates that make up pacquet (for example, `cli`,
  `package-manager`, `package-manifest`, `lockfile`, `store-dir`, `config`,
  `reporter`, `testing-utils`).
- `tasks/` — developer tooling: `integrated-benchmark`, `micro-benchmark`,
  `registry-mock`.
- `CONTRIBUTING.md` — commit-message format, writing style, setup, and the
  automated checks to run before submitting. Read it before submitting code.
- `CODE_STYLE_GUIDE.md` — manual code-style conventions beyond what `cargo
  fmt`, `taplo`, and clippy enforce: imports, modules, naming, ownership
  and borrowing, trait bounds, pattern matching, `pipe-trait`, error
  handling, test layout, and `Arc`/`Rc` cloning. Read it before submitting
  code.

The Rust workspace (`Cargo.toml`, `Cargo.lock`, `rust-toolchain.toml`,
`justfile`, `.cargo/`, `.taplo.toml`, etc.) lives at the **repo root**, not
inside `pnpm/`. Run `cargo` and `just` from the repo root.

## Commands

Build, check, lint, and test through the root `package.json` scripts, not by
calling `cargo` or `just` yourself. Each script wraps the `just` recipe or
node script it is listed with below and passes its arguments through. Going
through `pnpm` is what lets a task concurrency group (`concurrencyGroups`
in `pnpm-workspace.yaml`) hold the builds and test runs of every worktree on
a machine to a limit it can carry; a bare `cargo` slips past it. Drop down to `cargo` / `taplo` / etc. only for a
one-off that no script covers.

- `pnpm ready:rust` (`just ready`) — run the same checks CI runs (typos, fmt,
  check, test, lint). It runs all ~11,000 tests in the workspace. CI already
  does that on three platforms for every pull request, so run it locally only
  when a change reaches past the crates you can name (see
  [`CONTRIBUTING.md`](./CONTRIBUTING.md#automated-checks)).
- `pnpm test:rust-affected` (`just test-affected`) — the tests of the crates
  the working tree changes, the CLI end-to-end modules mapped to those crates,
  and the smoke profile when unselected crates depend on them. The default way
  to test a change; `--help` lists its flags.
- `pnpm test:rust -p <crate>` (`node pnpm/scripts/run-rust-tests.mjs`) — one
  crate's tests, with the sanitized environment `just test` uses.
  `-E '<filterset>'` narrows further: `test(<substring>)` for one test. Prefer
  `-p` over a `package()` filterset when picking crates by hand: `-p`
  restricts what cargo builds, a filterset only selects among what was built.
  Reach for `rdeps()` only at the edge of the dependency graph — for a core
  crate it selects most of the workspace. The crate-to-module map in
  `pnpm/scripts/test-affected.mjs` is the narrower default for end-to-end
  coverage. The [`testing-changes`](../.agents/skills/testing-changes/SKILL.md)
  skill covers extending that map.
- `pnpm test:rust-smoke` (`just smoke`) — one end-to-end test per area of CLI
  behavior, listed in the `smoke` profile in `.config/nextest.toml`.
  `test:rust-affected` runs it automatically when unselected crates depend on
  what changed, standing in for their full test sets; this runs it on its own.
- `pnpm test:rust` (`just test`) — `cargo nextest run` over the whole workspace.
- `pnpm ci:rust-test` / `pnpm ci:pnpr-test` (`just test-pacquet` /
  `just test-pnpr`) — one product's crates.
- `pnpm lint:rust` (`just lint`) — `cargo clippy --locked --workspace --all-targets -- --deny warnings`.
- `pnpm check:rust` (`just check`) — `cargo check --locked --workspace --all-targets`.
- `pnpm prove:rust` (`just creusot`) — the Creusot proofs. See
  [`VERIFICATION.md`](./VERIFICATION.md).
- `pnpm build:pnpm` — `cargo build --release --bin pnpm`.
- `just fmt` — the pinned fork (`node pnpm/scripts/rustfmt.mjs --all`) + `taplo format`.
- `just cli -- <args>` — run the pacquet binary.
- `just registry-mock <args>` — manage the mock registry used by tests.
- `just integrated-benchmark <args>` — compare revisions or compare against
  pnpm itself (see `CONTRIBUTING.md`).

Warnings are errors (`--deny warnings` in lint). Do not silence them with
`#[allow(...)]` unless there is a specific, justified reason.

## Tests

- Tests live alongside the code they exercise (standard Cargo layout) plus
  integration tests under each crate's `tests/`. Shared pacquet fixtures live
  under `crates/testing-utils/src/fixtures/`; registry package fixtures live
  under `../pnpr/.fixtures/packages/`.
- `pnpm-cli`'s end-to-end tests are a single Cargo target: each file under
  `crates/cli/tests/suite/` is a module of `tests/suite/main.rs`. Put a new
  test file there and declare it in `main.rs`. A file added directly under
  `crates/cli/tests/` becomes its own binary instead, and every such binary
  statically links the whole dependency graph — `pnpr` included — so it costs
  another ~240 MB to link on each change to the crate. `cargo nextest` runs
  every test in its own process regardless of how many binaries there are.
  Paths in file-relative macros (`include_str!`, `include_bytes!`) resolve
  against the containing file, so one written for `tests/` needs an extra
  `../` under `tests/suite/`. Watch for this when porting a test from a
  branch that predates the layout.
- Snapshot tests use `insta`. When an intentional change alters a snapshot,
  review the diff carefully, then accept with `cargo insta review`. Never
  accept snapshot changes blindly.
- Tests that need the mocked registry start `pnpr` through
  `pnpm-testing-utils-registry`; `cargo test` / `cargo nextest run` should not
  require a separate `just registry-mock launch` step.
- When temporarily breaking an implementation (to prove a test catches a
  regression, or for any other experiment), revert the temporary edit directly
  (or use `git restore <file>` when the file has no other unstaged changes),
  never by moving a saved backup copy into place. Cargo's freshness check is
  mtime-based, and an mtime-preserving restore leaves the binary compiled
  from the broken source looking fresh — later test runs then fail in
  impossible-looking, "flaky" ways with nothing pointing at the stale
  artifact. If test outcomes ever flip with no code change, `touch` the
  implementation file and rerun before debugging anything else.

### No "tolerant" tests for missing tools

Tests must not be tolerant of a missing build / runtime environment by
silently `return`-ing early when a tool isn't found. Patterns like:

```rust
fn skip_if_no_git() -> bool {
    if std::process::Command::new("git").arg("--version").output().is_err() {
        eprintln!("skipping: `git` not on PATH");
        return true;
    }
    false
}

#[test]
fn my_test() {
    if skip_if_no_git() {
        return;
    }
    // ...
}
```

are forbidden. If the test needs a tool, call into it and let the
existing `.unwrap()` / `.expect(...)` panic when the tool is absent — a
failing test in an under-provisioned environment is the correct signal.
Tolerance defeats the purpose of testing: if the environment really
doesn't have the required tools, that's the *environment's* fault and it
needs to be fixed.

This applies in particular to `git`, `node`, and `npm` — git is ubiquitous
on developer machines, and Node.js is a documented prerequisite for
building pnpm. There is no realistic environment in which pacquet's tests
should run *and* these tools should be absent.

The only marginally acceptable exception is platform-locked tools — APIs
or binaries that exist on one OS but not another. Even then, prefer
`#[cfg_attr(target_os = "windows", ignore = "...")]` (or the matching
`#[cfg(unix)]` gate already used in this crate for `/bin/sh` shims) over a
runtime probe-and-skip helper. The gate is visible to `cargo test` and
shows up in the test report; a silent `return` does not.

### Running tests narrowly

Running the full suite is slow. Target what you're working on. Run these
through `pnpm test:rust` rather than `cargo nextest` directly for anything
that exercises the CLI: it sanitizes the ambient npm and pnpm configuration
the way `just test` does.

```sh
# The crates the working tree changes
pnpm test:rust-affected

# One crate, one test, one module of pnpm-cli's suite. The suite is a single
# target, so a module filter replaces the per-file `--test <file_stem>`.
pnpm test:rust -p pnpm-lockfile
pnpm test:rust -E 'test(<name_substring>)'
pnpm test:rust -p pnpm-cli -E 'test(/^<file_stem>::/)'
```

CI runs the full suite on three platforms for every pull request, so a local
`pnpm ready:rust` is for changes whose affected set you cannot name, not a
step before every handoff. See
[`CONTRIBUTING.md`](./CONTRIBUTING.md#automated-checks).

### Process lifetime contract

What happens to the processes pnpm starts for scripts and commands when they,
or pnpm, end is a contract, written down in
[`crates/executor/PROCESS_LIFETIME.md`](./crates/executor/PROCESS_LIFETIME.md).
Its rule is that what a command leaves running outlives pnpm exactly when it
would outlive the command run without pnpm, apart from two stated
differences. Each row of the contract names the tests that pin it, most of
them in `crates/cli/tests/suite/process_lifetime/`.

- Treat a request to end, or to keep, some process that the contract says
  otherwise about as a change to the contract. Change `PROCESS_LIFETIME.md`
  first, give the reason for any new difference from the command run without
  pnpm, and update the tests its changed rows name, in the same PR.
- Never change or delete one of those tests on its own to make a change
  pass. A failure there means the change diverges from the contract.
- Exit through `pnpm_executor::exit` or return from `main`. Never call
  `std::process::exit` or a platform exit directly, and never silence the
  `clippy::disallowed_methods` lint that bans it: such an exit skips the
  release of the Windows Job Object and kills whatever the command left
  running.
- A review should flag a PR that changes how pnpm spawns, waits for,
  signals, or kills processes without checking it against the contract.

## Style

`CODE_STYLE_GUIDE.md` is the source of truth. Highlights:

- Choose owned vs. borrowed parameters to minimize copies; widen to the most
  encompassing type (`&Path` over `&PathBuf`, `&str` over `&String`) when it
  doesn't force extra copies.
- Prefer `Arc::clone(&x)` / `Rc::clone(&x)` over `x.clone()` for reference-
  counted types, so the cost is visible at the call site.
- Follow the test-logging guidance in the style guide — log before non-
  `assert_eq!` assertions, `dbg!` complex structures, skip logging for simple
  scalar `assert_eq!`.
- Follow [Rust API Guidelines](https://rust-lang.github.io/api-guidelines/naming.html)
  for naming.
- A `bool` stays a `bool` only while every use site reads as a predicate. A
  behavior switch, a bare `true`/`false` argument, or a `bool` in a tuple
  becomes an enum or a struct with named fields. A `bool` named for one of
  several alternatives becomes an enum of those alternatives. Flags that
  constrain each other become one enum of the reachable states, not a struct of
  named flags.
  See [Boolean parameters and fields](./CODE_STYLE_GUIDE.md#boolean-parameters-and-fields).
- **No star imports inside module bodies.** Write `use super::{Foo, bar}`
  instead of `use super::*;`, and the same for any other glob whose
  target is a module you control. Two forms stay allowed: external-crate
  preludes such as `use rayon::prelude::*;` and root-of-module
  re-exports such as `pub use submodule::*;` in a `lib.rs`. Name through
  `super::` only items the ancestor defines. Name an item it only imports
  by the path its `use` writes, such as `use std::collections::HashMap;`.
  See [No star imports](./CODE_STYLE_GUIDE.md#no-star-imports).

### Comments

Same baseline as [`../AGENTS.md`](../AGENTS.md#comments): write code that explains itself; comments are for the non-obvious *why*, not a translation of the *what*.

Rust-specific additions:

-   **Doc comments (`///`, `//!`) are rustdoc-visible API documentation.** Use them for item contracts. Put implementation-only rationale in regular `//` comments.
-   **Tests are documentation. Do not duplicate them in prose.** If a behavioral scenario, edge case, failure mode, or worked example is already captured by a test (its name, its setup, its assertions), do not also narrate it in the doc comment on the implementation. The doc comment should state the contract once; the test demonstrates the behavior. The same applies in reverse: a test's own doc comment should not re-explain what the asserts already say, only the *why* if it is not obvious.
-   **`// SAFETY:`, `// TODO:`, and similar prefixes are the exception.** They signal hidden invariants or known follow-ups that a reader cannot recover from the code alone.

Prefer renaming, restructuring, or extracting a helper over leaving a comment. Reach for prose only when the right names and types genuinely cannot carry the information.

### Preserve existing method chains

When editing existing code, do not break a method chain (including `pipe-trait`
`.pipe(...)` chains) into intermediate `let` bindings unless you can justify
the rewrite. Valid justifications include a chain that fails to compile after
your edit, a borrow checker rejection, a meaningful performance win from
splitting it up, or any other concrete reason the chain cannot stay as it is.
Refactoring for style alone is not a justification when the task is something
else. Keep the surrounding code shape intact and confine your edits to what
the task asks for.

When the change you need can fit inside the existing chain, keep it there.
For example, swapping a `PathBuf::from` allocation for a `Path::new` borrow:

```diff
 output
     .stdout
     .pipe(String::from_utf8)
     .expect("convert stdout to UTF-8")
     .trim_end()
-    .pipe(PathBuf::from)
+    .pipe(Path::new)
     .parent()
     .expect("parent of root manifest")
     .to_path_buf()
```

Do not flatten the chain just because you happen to be editing nearby:

```diff
-output
-    .stdout
-    .pipe(String::from_utf8)
-    .expect("convert stdout to UTF-8")
-    .trim_end()
-    .pipe(PathBuf::from)
-    .parent()
-    .expect("parent of root manifest")
-    .to_path_buf()
+let stdout = String::from_utf8(output.stdout).expect("convert stdout to UTF-8");
+Path::new(stdout.trim_end()).parent().expect("parent of root manifest").to_path_buf()
```

If you do need to break a chain, state the justification in your reply, the
commit message, or the PR description so a reviewer can confirm the rewrite
was warranted. If the rewrite is purely stylistic, raise it with the user as
its own change rather than including it in an unrelated edit.

## Code reuse (pacquet specifics)

The general "search before you write / extract shared code / prefer mature
crates / keep deps at the right level" rules from
[`../AGENTS.md`](../AGENTS.md#code-reuse-and-avoiding-duplication) apply.
Pacquet-specific notes:

- Shared helpers tend to live in `crates/fs`, `crates/testing-utils`,
  `crates/testing-utils-registry`, and `crates/diagnostics` — check there first.
- Check whether the workspace already depends on something suitable (see
  `[workspace.dependencies]` in the root `Cargo.toml`) before adding a new
  dependency.
- **Keep dependencies at the right level.** Add a new dependency to the
  specific crate that needs it, not to the workspace root or to a shared
  crate unless multiple crates actually depend on it.

## Errors and diagnostics

User-facing errors go through `miette` via the `pnpm-diagnostics` crate.
Error codes are part of the public contract, not an implementation detail. See
<https://pnpm.io/errors> for the canonical list.

## Commit and PR hygiene

- Keep commits focused. A bug fix commit should not also refactor or
  reformat unrelated code.
- Before pushing, run `typos`, the formatter, `pnpm check:rust`,
  `pnpm lint:rust`, and the tests for the crates you touched. Keep `check` and
  `lint` workspace-wide; scope the tests. Reach for the full `pnpm ready:rust`
  only when the change reaches past the crates you can name — CI runs the
  whole suite on three platforms anyway. See
  [`CONTRIBUTING.md`](./CONTRIBUTING.md#automated-checks) and the
  [`testing-changes`](../.agents/skills/testing-changes/SKILL.md) skill.
- The repo-wide `pre-push` git hook (`.config/githooks/pre-push`) runs `pnpm run pre-push:rust`
  (`pnpm/scripts/pre-push-rust.sh`), which checks `rustfmt`, `taplo`, `cargo clippy` (with `--all-targets -D
  warnings`), `cargo doc` (with `RUSTDOCFLAGS=-D warnings`), and `cargo
  dylint`. Make sure your environment
  can run cargo (the hook needs it) before pushing. With `cargo-dylint` missing, the hook fails: `just init` installs it.

### Commit messages

Conventional Commits applies (see
[`../AGENTS.md`](../AGENTS.md#commit-messages) for the full type list). Use
a scope that names the crate or area being touched, matching the existing
history (`git log --oneline` for examples). Pacquet adds one type beyond the
standard list:

- `bench`: benchmark-only changes.

Examples (from this repo's history):

```
fix(network): set explicit timeouts on default reqwest client
feat(lockfile): support npm-alias dependencies in snapshots
perf(store-dir): share one read-only StoreIndex across cache lookups
```

## Things not to do

- A dependency that is already declared in `[workspace.dependencies]` in the
  root `Cargo.toml` may be added to any crate that needs it.
- Do not add a dependency that is not already declared in the workspace
  without an explicit human request. If there is a clear benefit and
  justification for pulling in a new third-party crate, ask the human to
  approve it and to add it to `[workspace.dependencies]` rather than adding
  it yourself. Consult `.config/deny.toml` when evaluating candidates.
- Do not introduce `unsafe` outside the crates
  [`UNSAFE_POLICY.md`](../UNSAFE_POLICY.md) names. A foreign call goes into the
  `pnpm-ffi-*` crate that owns its surface; every other crate takes the
  workspace's `unsafe_code` lint, and `cargo test -p pnpm-unsafe-audit`
  says so.
- Do not disable lints, tests, or CI checks to make a PR green.
- Do not change what happens to the processes a command leaves running without
  changing [`PROCESS_LIFETIME.md`](./crates/executor/PROCESS_LIFETIME.md)
  first (see [Process lifetime contract](#process-lifetime-contract)).
