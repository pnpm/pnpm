# Verification with Creusot

[Creusot](https://github.com/creusot-rs/creusot) proves contracts on Rust code: preconditions, postconditions, type invariants, loop invariants, and the absence of panics and overflow. The proofs run as `cargo creusot`, which compiles a crate with the `creusot` cfg set and hands what it proves to the SMT solvers.

The verified crates are the workspace members that take `creusot-std` under `[target.'cfg(creusot)'.dependencies]`. Each crate's root documentation says what is proved about it.

## Running the proofs

Once per machine, on x86_64 Linux with glibc:

```sh
sudo install -d -o "$(id -u)" -g "$(id -g)" /opt/creusot-why3
just install-creusot
export PATH="$HOME/.local/share/creusot/bin:$PATH"
```

`just install-creusot` installs the release of [creusot-prebuilt](https://github.com/KSXGitHub/creusot-prebuilt) that `pnpm/scripts/install-creusot.mjs` pins, with the nightly it builds with and the SMT solvers. The script pins every file it downloads by SHA-256 and refuses one that hashes to anything else:

- The release's archives, downloaded directly from the release.
- The nightly's `rustc`, `rust-std` and `cargo` components. The script installs them itself, replacing that nightly's directory under `~/.rustup/toolchains`, rather than asking rustup for them.
- The solvers, which `creusot-install` downloads. It carries their hashes, and it is one of the pinned archives.

Moving to a newer release means copying the archive table from the release's `release.json`, and the component hashes from Rust's channel manifest for the nightly's date. `just install-creusot --downloads <dir>` keeps each verified download in `<dir>`, and reuses a kept file only while it still matches its pin.

Then, from the repository root:

```sh
pnpm prove:rust                 # `just creusot`: every verified crate
just creusot --no-cache         # ignore the prover cache
cargo creusot -p <crate>        # one crate
```

`just creusot` fails unless `cargo creusot` proved every Coma file it generated. `cargo creusot` itself exits 0 when `why3find` cannot read them, which a Why3 whose plugins came from two builds causes: install a release into an empty `/opt/creusot-why3`. `just creusot` also fails when rustc warns about a crate the Creusot build compiles, where `cargo creusot` alone prints the warning and goes on.

A run writes these at the repository root, all ignored by git: `verif/` holds the generated Coma, `why3find.proofs/` the prover each goal took, and `.why3find/` the prover cache. `why3find.json` configures the provers and is committed.

Before pushing a new or changed proof, prove the Coma files it changed as CI will. CI has only the hints its own earlier runs left, so it searches again for a new goal's proof within the time limit, and a solver's time on a goal varies from run to run. A goal that a local run proved once near the limit, and then replayed from its hint or the prover cache, can fail there. Neither the hints nor the cache is wrong, since each records a proof that was found. To prove just those files without either, delete their entries from `why3find.proofs`, which are named after the Coma paths, and run `cargo creusot -p <crate> --no-cache <pattern>` with a pattern such as `impl_TarjanWalk::step` or `lemmas::*`. Adding `--why3find-arg=-t --why3find-arg=0.5` halves the limit and shows the goals close to it.

## How a crate is verified

- **The whole crate is translated.** Creusot proves every function of the crate it is pointed at, and a `PartialEq` impl, a `serde` derive, or an `async fn` there each needs Creusot support of its own. So verified code lives in a small crate with no I/O, which the crates that do I/O depend on.
- **Ordinary builds compile no Creusot.** `creusot-std` is LGPL-2.1-or-later, and `.config/deny.toml` allows it only because no shipped build compiles it. A crate takes it, and `pnpm-creusot-models`, under `[target.'cfg(creusot)'.dependencies]`. Every contract is a `#[cfg_attr(creusot, requires(...))]`, and every item that exists for the proof is `#[cfg(creusot)]`.
- **What exists for the proof** sits in three `#[cfg(creusot)]` modules:
  - `logic`: the logic functions and predicates, and the `View` and `Invariant` impls. The contracts are stated in these, so the module is `pub` for a verified caller in another crate.
  - `lemmas`: the logic functions that return nothing, whose contract is the fact they prove, and the `#[check(ghost)]` functions that a proof calls from `ghost!` for the same purpose. A proof calls one to use that fact, and the module is `pub`, so a verified caller in another crate can call one as well.
  - `theorems`: properties stated for all inputs. A theorem is a verified function whose contract is the property, and proving it is a test that passes on every input at once. Nothing calls one, so the module is private, declared beside `mod tests` with `#[expect(dead_code, reason = "a theorem is proved, never called")]`.

  `pnpm-creusot-models` proves no code of its own, so its modules follow what each one describes, such as `utf8` and `str_model`. Its `theorems` holds the verified callers that check its contracts.
- **Only rustc's lints read a module that exists only under `cfg(creusot)`.** Clippy and Dylint build without that cfg, so their rustc never loads the file of a `#[cfg(creusot)] mod`. The Creusot build compiles it, and `just creusot` fails on any rustc warning there. The perfectionist rules that read the source before `cfg` is applied see only the `#[cfg(creusot)]` code in a file the ordinary build compiles, such as a `proof_assert!` in a verified function. Whoever writes proof code applies the repository's other lints to it by hand. Import a `creusot_std` item from the module that defines it, such as `creusot_std::logic::Seq` or `creusot_std::macros::ensures`, not through `creusot_std::prelude`, which perfectionist flags in ordinary code. The prelude glob would also replace the `Clone`, `PartialEq` and `Default` derives and `vec!` with Creusot's own.
- **Calls into the standard library or a third-party crate** need a contract. `creusot-std` covers much of `std`. The rest goes in `pnpm-creusot-models`, whose crate documentation says how each contract is checked against the function it describes.

## Passing a fact between functions

A fact about one value travels in the value's type, not in a precondition that every consumer restates.

- Wrap the value in a type with private fields, and state the fact as the type's `impl Invariant`. Creusot proves the invariant wherever code passes the value to a function or returns it, and wherever a `&mut` borrow of it ends. Every verified function that takes the value assumes it.
- Give the type one constructor whose `#[requires]` is the fact, so the code that builds the value proves the fact once, at that call.
- Keep that constructor private. Only `cargo creusot` checks a precondition, so a caller in another crate could build the type with the fact false. Code outside the crate gets the type from a function that establishes the fact itself, as `split_name_suffix` does.
- Mark the invariant `#[logic(open)]` and state it over public logic functions rather than the private fields, so a verified crate downstream can read it. A logic function that reads a field stays `open(crate)`.
- A consumer or a theorem takes the type instead of a precondition. `written_key_reads_back` takes a `KeyName` and states nothing about the name.
- A fact that relates several values, such as a key being a name and a suffix joined by `@`, stays a `#[requires]`, since no one argument can carry it.

`KeyName` and `Scope` in `pnpm-pkg-name-split` are examples, and so is `StronglyConnectedComponents`.

## Explicit proof steps

An explicit proof step is a `proof_assert!` or a lemma call that states a fact the provers would otherwise have to find. why3find tries each goal whole, with every prover at the `fast` limit and then at the `time` limit, before it splits the goal with the `tactics` in `why3find.json`. A clause the provers cannot see at once costs all of those attempts. A step that states the clause first is a goal proved at the first attempt, and it adds proof text to the code.

Keep the steps a change adds only if, together, they cut the cold proving time of the Coma files they touch by at least 20%. CI proves a changed goal without a hint, so this is the time a commit that changes one of those proofs spends. A crate's cold run is a poor measure. It proves its files in parallel, which spreads the saving across the cores, and two cold runs of one version can differ by more than the saving.

To measure:

1. List the touched Coma files, including any that a new lemma adds. Pick unchanged files of similar size in the same crate as controls.
2. After checking out a version, run `cargo creusot -p <crate> --only coma` untimed. It rebuilds the crate and writes its Coma.
3. Prove each touched and control file alone: delete its `why3find.proofs` entry, then time `cargo creusot -p <crate> --no-cache <pattern>`.
4. Run three passes per version, in the order before, after, after, before, before, after.
5. Keep the steps if:
   - after subtracting the controls' change, the sum of the touched files' median times falls by at least 20%;
   - every pass of the new version proves the touched files in less total time than every pass of the old one;
   - no touched file's median time rose.

## What is trusted

- Every contract and logic axiom in `pnpm-creusot-models`, and the `std` contracts in `creusot-std`.
- Creusot, Why3, and the solvers.
- Termination: Creusot proves a function correct if it returns, unless the function carries `#[check(terminates)]`.
