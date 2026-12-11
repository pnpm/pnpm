//! Generated sequences of filtered installs, manifest edits, and per-project
//! lockfile deletions, each step checked against the oracle (pnpm/tasks#219).
//!
//! The scenarios in [`super`] are written by hand; this module draws short
//! sequences from a deterministic generator instead, so a failure names its
//! seed and reproduces exactly. Every step ends in
//! [`Scenario::check_run_gates_allowing`], and the sequence ends in
//! [`Scenario::check_gates_allowing`], each against a clean install of the
//! same sources.
//!
//! The sequences run on v12 only: random sequences can reach states where
//! the v11 and v12 run gates still disagree, which the peer-convergence CI
//! job pins on the hand-written scenarios (pnpm/tasks#219), and driving
//! every step with all three drivers exceeds that job's per-test timeout.

use super::{
    AllowedRefusal,
    Layout,
    PROJECTS,
    Scenario,
};

use serde_json::json;

/// A deterministic xorshift64* generator, so a failing sequence reproduces
/// from its seed alone.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        let mut state = self.0;
        state ^= state >> 12;
        state ^= state << 25;
        state ^= state >> 27;
        self.0 = state;
        state.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    #[expect(clippy::cast_possible_truncation, reason = "the remainder is below `bound`")]
    fn below(&mut self, bound: usize) -> usize {
        (self.next() % bound as u64) as usize
    }
}

/// A mutation a generated sequence applies between gate checks.
#[derive(Debug)]
enum Op {
    FullInstall,
    FilteredInstall(usize),
    /// Edit the manifest of `project` to dependency set `set`.
    EditManifest(usize, usize),
    /// Delete the lockfile that records `project`, then install. The gates'
    /// designed answer to a missing wanted lockfile, accepting the current
    /// one as a stand-in and restoring the wanted one, is pinned by
    /// `verify_deps_before_run`; here the oracle checks that the install
    /// after the deletion converges to what a clean install makes.
    DeleteLockfileThenInstall(usize),
}

/// The dependency sets an edit rotates among: packages the fixture registry
/// serves. `c` keeps its workspace dependency on `a`.
const DEP_SETS: [&str; 3] = [
    r#"{ "@pnpm.e2e/foo": "100.0.0" }"#,
    r#"{ "@pnpm.e2e/pkg-with-1-dep": "100.0.0" }"#,
    r#"{ "@pnpm.e2e/bar": "100.0.0" }"#,
];

impl Op {
    fn draw(rng: &mut Rng) -> Self {
        match rng.below(4) {
            0 => Op::FullInstall,
            1 => Op::FilteredInstall(rng.below(PROJECTS.len())),
            2 => Op::EditManifest(rng.below(PROJECTS.len()), rng.below(DEP_SETS.len())),
            _ => Op::DeleteLockfileThenInstall(rng.below(PROJECTS.len())),
        }
    }

    fn apply(&self, scenario: &Scenario) {
        match self {
            Op::FullInstall => {
                scenario.install(&[]);
            }
            Op::FilteredInstall(project) => {
                scenario.install(&["--filter", PROJECTS[*project]]);
            }
            Op::EditManifest(project, set) => {
                let project = PROJECTS[*project];
                let mut dependencies: serde_json::Value =
                    serde_json::from_str(DEP_SETS[*set]).expect("a dep set");
                if project == "c" {
                    dependencies["a"] = json!("workspace:*");
                }
                scenario.set_dependencies(project, &dependencies);
            }
            Op::DeleteLockfileThenInstall(project) => {
                let lockfile = scenario.lockfile_of(PROJECTS[*project]);
                if lockfile.exists() {
                    std::fs::remove_file(&lockfile).expect("delete the lockfile");
                }
                scenario.install(&[]);
            }
        }
    }

    /// Whether a full install brings every project up to date with the
    /// manifests.
    const fn installs_everything(&self) -> bool {
        matches!(self, Op::FullInstall | Op::DeleteLockfileThenInstall(_))
    }
}

/// One generated sequence: an install, then `steps` mutations, each followed
/// by the oracle check of every run gate, and the check of every gate at the
/// end. Only the final check installs, so each mutation faces the edits and
/// filtered installs the earlier ones left behind.
fn generated_sequence(layout: Layout, seed: u64, steps: usize) {
    let mut scenario = Scenario::new(layout);
    scenario.install(&[]);
    scenario.check_gates();
    let mut rng = Rng(seed);
    // An edit to `a`, which `c` depends on, holds `c`'s command too until a
    // full install, and the run gate's workspace-wide input comparison
    // refuses it although a clean install changes nothing in `c`'s own view:
    // the documented refusal the oracle allows (pnpm/tasks#219).
    let mut allowed = AllowedRefusal::None;
    for step in 0..steps {
        let op = Op::draw(&mut rng);
        eprintln!("generated sequence {seed:#x} step {step}: {op:?}");
        op.apply(&scenario);
        if op.installs_everything() {
            allowed = AllowedRefusal::None;
        } else if matches!(op, Op::EditManifest(0, _)) {
            allowed = AllowedRefusal::Run;
        }
        scenario.check_run_gates_allowing(allowed);
    }
    scenario.check_gates_allowing(allowed);
}

const GENERATED_LAYOUTS: [(Layout, u64); 4] = [
    (
        Layout { hoisted: false, shared_lockfile: true, inject_workspace_packages: false },
        0x9E37_79B9_7F4A_7C15,
    ),
    (
        Layout { hoisted: false, shared_lockfile: false, inject_workspace_packages: false },
        0x2545_F491_4F6C_DD1D,
    ),
    (
        Layout { hoisted: true, shared_lockfile: true, inject_workspace_packages: false },
        0xBF58_476D_1CE4_E5B9,
    ),
    (
        Layout { hoisted: true, shared_lockfile: false, inject_workspace_packages: false },
        0x94D0_49BB_1331_11EB,
    ),
];

/// Sequences per layout: the seed names the sequence in a failure.
#[test]
fn generated_sequences() {
    for (layout, seed) in GENERATED_LAYOUTS {
        for sequence in 0..2u64 {
            generated_sequence(layout, seed.wrapping_add(sequence * 0x1000), 6);
        }
    }
}
