use super::{
    super::{
        AssembleReleasePlanOptions,
        assemble_release_plan,
    },
    assemble,
    make_intent,
    make_project,
    release,
    release_names,
    twins,
};
use crate::{
    ledger::{
        Ledger,
        LedgerEntry,
    },
    settings::VersioningSettings,
};
use indexmap::IndexMap;
use pretty_assertions::assert_eq;

#[test]
fn ignored_packages_neither_release_nor_propagate() {
    let projects = [
        make_project("lib", "1.0.0", &[]),
        make_project("frozen", "1.0.0", &[("lib", "workspace:*")]),
    ];
    let intents = [make_intent("one", &[("lib", "major")])];
    let versioning =
        VersioningSettings { ignore: vec!["frozen".to_string()], ..VersioningSettings::default() };
    let plan = assemble(&projects, &intents, &Ledger::new(), Some(&versioning));
    assert_eq!(release_names(&plan), ["lib"]);
}

#[test]
fn a_name_shared_by_two_projects_is_ambiguous_and_must_be_referenced_by_directory() {
    let intents = [make_intent("one", &[("pnpm", "patch")])];
    let err = assemble_release_plan(
        &twins(),
        std::path::Path::new("/ws"),
        &intents,
        &Ledger::new(),
        None,
        &AssembleReleasePlanOptions::default(),
    )
    .expect_err("plan must fail");
    assert!(err.to_string().contains("matches multiple workspace projects"), "unexpected: {err}");

    let intents = [make_intent("one", &[("./pnpm/npm/pnpm", "patch")])];
    let plan = assemble(&twins(), &intents, &Ledger::new(), None);
    assert_eq!(plan.releases.len(), 1);
    assert_eq!(plan.releases[0].dir, "pnpm/npm/pnpm");
    assert_eq!(plan.releases[0].version.next, "12.0.1");
}

#[test]
fn the_changelog_takes_the_highest_bump_across_name_and_directory_references() {
    let projects = [make_project("lib", "1.0.0", &[])];
    for releases in [
        [("lib", "none"), ("./lib", "minor")],
        [("./lib", "minor"), ("lib", "none")],
        [("lib", "patch"), ("./lib", "minor")],
        [("./lib", "minor"), ("lib", "patch")],
    ] {
        let intents = [make_intent("one", &releases)];
        let plan = assemble(&projects, &intents, &Ledger::new(), None);
        let lib = release(&plan, "lib");
        assert_eq!(lib.version.next, "1.1.0");
        let section = crate::changelog::compose_changelog_section(lib);
        eprintln!("SECTION:\n{section}\n");
        assert_eq!(section, "## 1.1.0\n\n### Minor Changes\n\n- summary of one\n");
    }
}

#[test]
fn ledger_consumption_attributes_by_directory_when_names_collide() {
    let intents = [make_intent("one", &[("./pnpm11/pnpm", "patch"), ("./pnpm/npm/pnpm", "patch")])];
    let mut consumed = Ledger::new();
    consumed.insert(
        "pnpm@12.0.1".to_string(),
        LedgerEntry::Attributed {
            dir: "pnpm/npm/pnpm".to_string(),
            intents: vec!["one".to_string()],
        },
    );
    let plan = assemble(&twins(), &intents, &consumed, None);
    // The Rust line already consumed the intent; only the TS line still
    // releases.
    assert_eq!(release_names(&plan), ["pnpm"]);
    assert_eq!(plan.releases[0].dir, "pnpm11/pnpm");
}

#[test]
fn lanes_keyed_by_directory_path_apply_to_the_right_twin() {
    let intents = [make_intent("one", &[("./pnpm11/pnpm", "patch"), ("./pnpm/npm/pnpm", "minor")])];
    let versioning = VersioningSettings {
        lanes: IndexMap::from([("./pnpm/npm/pnpm".to_string(), "alpha".to_string())]),
        ..VersioningSettings::default()
    };
    let plan = assemble(&twins(), &intents, &Ledger::new(), Some(&versioning));
    let ts_line = plan.releases
        .iter()
        .find(|release| release.dir == "pnpm11/pnpm")
        .expect("ts");
    let rust_line = plan.releases
        .iter()
        .find(|release| release.dir == "pnpm/npm/pnpm")
        .expect("rust");
    assert_eq!(ts_line.version.next, "11.0.1");
    assert_eq!(rust_line.version.next, "12.1.0-alpha.0");
}
