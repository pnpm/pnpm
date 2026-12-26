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

`just install-creusot` installs the [creusot-prebuilt](https://github.com/KSXGitHub/creusot-prebuilt) release that `pnpm/scripts/install-creusot.mjs` pins, and the nightly it was built with. The script refuses a download whose SHA-256 differs from its pin, and replaces rustup's directory for that nightly. It installs the SMT solvers with pnpm, at the versions [`.config/creusot-provers`](../.config/creusot-provers/package.json) pins. Its header says how to move the pins and keep downloads.

Then, from the repository root:

```sh
pnpm prove:rust                 # `just creusot`: every verified crate
just creusot --no-cache         # ignore the prover cache
cargo creusot -p <crate>        # one crate
```

`just creusot` fails unless it proved every Coma file it generated, and on any rustc warning in the crates it builds. `cargo creusot` alone checks neither, and exits 0 when why3find cannot read the Coma files, as with a Why3 whose plugins came from two builds: install a release into an empty `/opt/creusot-why3`.

A run writes these at the repository root, all ignored by git: `verif/` holds the generated Coma, `why3find.proofs/` the prover each goal took, and `.why3find/` the prover cache. `why3find.json` configures the provers and is committed.

Before pushing a new or changed proof, prove the Coma files it changed as CI does. CI keeps only the hints of its own earlier runs, so it searches afresh for a changed goal's proof. A goal a local run proved near the time limit can fail there. To prove them without hints or cache, delete their entries from `why3find.proofs`, which are named after the Coma paths. Then run `cargo creusot -p <crate> --no-cache <pattern>`, with a pattern such as `lemmas::*`. Adding `--why3find-arg=-t --why3find-arg=0.5` halves the time limit and shows the goals close to it.

## How a crate is verified

- **Every item of the crate is translated unless it opts out.** Creusot proves every function of the crate it is pointed at. An item leaves the proof only when `#[cfg(not(creusot))]` compiles it out, or when it is a function or a module marked `#[trusted]`, whose contracts Creusot then assumes. `#[trusted]` on an impl block exempts none of its methods.
  - Under Creusot, an `async fn`, a `serde` derive, and a `PartialEq` derive on a type without a `DeepModel` fail to compile, and a call to a function without a contract fails its caller's proof.
  - In a crate that does I/O, opting each of those out spreads proof attributes through code that no proof covers. So verified code lives in a small crate with no I/O, which the crates that do I/O depend on.
- **Ordinary builds compile no Creusot.** `creusot-std` is LGPL-2.1-or-later, and `.config/deny.toml` allows it only because no shipped build compiles it. A crate takes it, and `pnpm-creusot-models`, under `[target.'cfg(creusot)'.dependencies]`. Every contract is a `#[cfg_attr(creusot, requires(...))]`, and every item that exists for the proof is `#[cfg(creusot)]`.
- **What exists for the proof** sits in three `#[cfg(creusot)]` modules:
  - `logic`: the logic functions and predicates the contracts are stated in, and the `View` and `Invariant` impls. It is `pub`, for verified callers in other crates.
  - `lemmas`: the logic functions that return nothing, whose contract is the fact they prove, and the `#[check(ghost)]` functions a proof calls from `ghost!`. It is `pub` for the same reason.
  - `theorems`: properties stated for all inputs, each a verified function whose contract is the property. Nothing calls a theorem, so the module is private, declared beside `mod tests` with an `expect(dead_code)`.

  `pnpm-creusot-models` proves no code of its own, so its modules follow what each one describes, and its `theorems` holds the verified callers that check its contracts.
- **Only rustc's lints read a module that exists only under `cfg(creusot)`.** Clippy and Dylint build without that cfg, and `just creusot` fails on rustc's warnings. Apply the repository's other lints to proof code by hand. Import a `creusot_std` item from the module that defines it, such as `creusot_std::logic::Seq`, not through `creusot_std::prelude`, which perfectionist flags in ordinary code. The prelude glob would also replace the `Clone`, `PartialEq` and `Default` derives and `vec!` with Creusot's own.
- **Calls into the standard library or a third-party crate** need a contract. `creusot-std` covers much of `std`. The rest goes in `pnpm-creusot-models`, whose crate documentation says how each contract is checked against the function it describes.

## Passing a fact between functions

A fact about one value travels in the value's type, not in a precondition that every consumer restates.

- Wrap the value in a type with private fields, and state the fact as the type's `impl Invariant`. Creusot proves the invariant wherever code passes the value to a function or returns it, and wherever a `&mut` borrow of it ends. Every verified function that takes the value assumes it.
- Give the type one constructor whose `#[requires]` is the fact, so the code that builds the value proves the fact once, at that call.
- Keep that constructor private. Only `cargo creusot` checks a precondition, so a caller in another crate could build the type with the fact false. Code outside the crate gets the type from a function that establishes the fact itself.
- Mark the invariant `#[logic(open)]` and state it over public logic functions rather than the private fields, so a verified crate downstream can read it. A logic function that reads a field stays `open(crate)`.
- A consumer or a theorem takes the type instead of a precondition.
- A fact that relates several values, such as a key being a name and a suffix joined by `@`, stays a `#[requires]`, since no one argument can carry it.

`KeyName` and `Scope` in `pnpm-pkg-name-split` are examples, and so is `StronglyConnectedComponents`.

## Explicit proof steps

An explicit proof step is a `proof_assert!` or a lemma call that states a fact the provers would otherwise have to find. It can save a goal a round of prover timeouts, and it adds proof text to the code.

Keep the steps a change adds only if, together, they cut the cold proving time of the Coma files they touch by at least 20%. That is the time CI spends on a commit that changes one of those proofs. Measure files, not a crate's cold run. A crate proves its files in parallel, which spreads the saving across the cores, and two of its cold runs can differ by more than the saving.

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

- Every contract and logic axiom in `pnpm-creusot-models`, and the `std` contracts in `creusot-std`. Those leave out the panic when a `Vec` or `String` would grow past `isize::MAX` bytes, so a proof that a function does not panic does not cover it.
- Creusot, Why3, and the solvers.
- Termination: Creusot proves a function correct if it returns, unless the function carries `#[check(terminates)]`.
