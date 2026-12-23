use super::{
    super::{
        AssembleReleasePlanOptions,
        DependencyField,
        DependencyUpdate,
        ManifestDependency,
        ReleaseCause,
        WorkspaceProject,
        assemble_release_plan,
    },
    assemble,
    epic,
    ledger,
    make_intent,
    make_project,
    release,
    release_names,
};
use crate::{
    ledger::Ledger,
    settings::{
        ReleaseBumpType,
        VersioningSettings,
    },
};
use pretty_assertions::assert_eq;
use std::{
    collections::HashSet,
    path::PathBuf,
};

fn chain_project(index: usize, version: &str, spec: &str) -> WorkspaceProject {
    let deps = if index == 0 {
        Vec::new()
    } else {
        vec![ManifestDependency {
            field: DependencyField::Dependencies,
            alias: format!("pkg-{}", index - 1),
            spec: spec.to_string(),
        }]
    };
    WorkspaceProject {
        root_dir: PathBuf::from(format!("/ws/pkg-{index}")),
        private: false,
        name: Some(format!("pkg-{index}")),
        version: Some(version.to_string()),
        prod_dependencies: deps,
    }
}

fn large_monorepo_fixture()
-> (Vec<WorkspaceProject>, Vec<crate::ChangeIntent>, Ledger, VersioningSettings) {
    let total_projects = 400;
    let mut projects: Vec<WorkspaceProject> = (0..total_projects)
        .map(|index| {
            let version = if index < 60 { "2.1.0-alpha.1" } else { "1.0.0" };
            let spec = if index % 4 == 0 { "workspace:*" } else { "workspace:^" };
            chain_project(index, version, spec)
        })
        .collect();
    projects[100].version = Some("2.1.0-alpha.0".to_string());
    projects[300].version = Some("11.0.0".to_string());
    projects[301].version = Some("1100.0.0".to_string());
    projects[302].version = Some("1100.2.0".to_string());

    let mut intents: Vec<_> = (0..250)
        .map(|index| {
            let pkg_a = format!("pkg-{}", index % 80);
            let pkg_b = format!("pkg-{}", (index * 3 + 5) % 200);
            let bump_a = if index % 25 == 0 { "major" } else { "patch" };
            make_intent(&format!("intent-{index:03}"), &[(&pkg_a, bump_a), (&pkg_b, "minor")])
        })
        .collect();
    intents.push(make_intent("intent-epic", &[("pkg-300", "major")]));
    intents.push(make_intent("intent-fixed", &[("pkg-120", "minor")]));
    // Reverse input order so assertions distinguish input order from lexical sorting.
    intents.reverse();

    // pkg-59 is on lane alpha with minor consumed and a pending patch -> 2.1.0-alpha.2.
    // pkg-100 graduated off its lane with minor consumed and no pending intents -> 2.1.0.
    let consumed = ledger(&[
        ("pkg-59@2.1.0-alpha.0", &["intent-059"]),
        ("pkg-100@2.1.0-alpha.0", &["intent-020"]),
    ]);
    let lanes = (0..60)
        .map(|index| (format!("pkg-{index}"), "alpha".to_string()))
        .collect();
    let versioning = VersioningSettings {
        lanes,
        fixed: vec![vec!["pkg-120".to_string(), "pkg-121".to_string(), "pkg-122".to_string()]],
        epics: vec![epic("pkg-300", &["pkg-301", "pkg-302"])],
        ..VersioningSettings::default()
    };
    (projects, intents, consumed, versioning)
}

#[test]
fn large_monorepo_release_plan_preserves_exact_versions_causes_deps_and_intent_order() {
    let (projects, intents, consumed, versioning) = large_monorepo_fixture();
    let plan = assemble(&projects, &intents, &consumed, Some(&versioning));

    let pkg_59 = release(&plan, "pkg-59");
    assert_eq!(pkg_59.version.next, "2.1.0-alpha.2");
    assert!(
        !pkg_59.intents
            .iter()
            .any(|intent| intent.id == "intent-059"),
        "lane-consumed intent must wait for graduation",
    );

    // pkg-121 also receives direct intent bumps in large_monorepo_fixture.
    for name in ["pkg-120", "pkg-121", "pkg-122"] {
        let member = release(&plan, name);
        assert_eq!(member.version.next, "1.1.0");
    }
    let pkg_121_causes = &release(&plan, "pkg-121").causes;
    dbg!(pkg_121_causes);
    assert!(pkg_121_causes.contains(&ReleaseCause::Fixed));

    assert_eq!(release(&plan, "pkg-300").version.next, "12.0.0");
    assert_eq!(release(&plan, "pkg-301").version.next, "1200.0.0");
    assert_eq!(release(&plan, "pkg-302").version.next, "1200.0.0");

    let input_order: Vec<&str> = intents
        .iter()
        .map(|intent| intent.id.as_str())
        .collect();
    for planned in &plan.releases {
        let ids: Vec<&str> = planned.intents
            .iter()
            .map(|intent| intent.id.as_str())
            .collect();
        let present: HashSet<&str> = ids.iter().copied().collect();
        let expected: Vec<&str> = input_order
            .iter()
            .copied()
            .filter(|id| present.contains(id))
            .collect();
        assert_eq!(ids, expected, "intent order drifted for {}", planned.name);
    }

    let names = release_names(&plan);
    let mut sorted_names = names.clone();
    sorted_names.sort_unstable();
    assert_eq!(names, sorted_names);
}

#[test]
fn filtered_selection_expands_across_chain_and_seeds_downstream_intents() {
    let mut projects: Vec<WorkspaceProject> = (0..150)
        .map(|index| {
            let spec = if index <= 30 { "workspace:^" } else { "workspace:*" };
            chain_project(index, "1.0.0", spec)
        })
        .collect();
    // Break the chain at pkg-31 so only 0..=30 belong to the filtered cascade.
    projects[31].prod_dependencies.clear();

    let mut intents: Vec<_> = (0..=30)
        .map(|index| {
            make_intent(&format!("cascade-{index:02}"), &[(&format!("pkg-{index}"), "major")])
        })
        .collect();
    intents.push(make_intent("unrelated-major", &[("pkg-100", "major")]));

    let opts = AssembleReleasePlanOptions {
        filter: Some(HashSet::from(["pkg-0".to_string()])),
        ..AssembleReleasePlanOptions::default()
    };
    let plan = assemble_release_plan(
        &projects,
        std::path::Path::new("/ws"),
        &intents,
        &Ledger::new(),
        None,
        &opts,
    )
    .expect("filtered cascade assembles");

    assert_eq!(plan.releases.len(), 31);
    for index in 0..=30 {
        let planned = release(&plan, &format!("pkg-{index}"));
        assert_eq!(planned.version.next, "2.0.0");
        assert_eq!(planned.version.bump, ReleaseBumpType::Major);
        if index > 0 {
            assert_eq!(
                planned.dependency_updates,
                vec![DependencyUpdate {
                    name: format!("pkg-{}", index - 1),
                    new_version: "2.0.0".to_string(),
                }],
            );
            assert_eq!(planned.causes, vec![ReleaseCause::Dependencies, ReleaseCause::Intent]);
        }
    }
    assert!(
        plan.releases
            .iter()
            .all(|planned| planned.name != "pkg-100"),
        "unrelated package must stay outside filtered plan",
    );
}

#[test]
fn duplicate_edges_on_same_target_record_single_dependency_update_with_latest_version() {
    let lib = make_project("lib", "1.0.0", &[]);
    let app = WorkspaceProject {
        root_dir: PathBuf::from("/ws/app"),
        private: false,
        name: Some("app".to_string()),
        version: Some("1.0.0".to_string()),
        prod_dependencies: vec![
            ManifestDependency {
                field: DependencyField::Dependencies,
                alias: "lib".to_string(),
                spec: "workspace:^".to_string(),
            },
            ManifestDependency {
                field: DependencyField::PeerDependencies,
                alias: "lib".to_string(),
                spec: "workspace:~".to_string(),
            },
        ],
    };
    let fixed_peer = make_project("lib-peer", "2.0.0", &[]);
    let intents = [make_intent("one", &[("lib", "patch")])];
    let versioning = VersioningSettings {
        fixed: vec![vec!["lib".to_string(), "lib-peer".to_string()]],
        ..VersioningSettings::default()
    };

    let plan = assemble(&[lib, app, fixed_peer], &intents, &Ledger::new(), Some(&versioning));
    let app_release = release(&plan, "app");
    assert_eq!(app_release.version.next, "1.0.1");
    assert_eq!(
        app_release.dependency_updates,
        vec![DependencyUpdate { name: "lib".to_string(), new_version: "2.0.1".to_string() }],
    );
}

#[test]
fn overlapping_fixed_groups_settle_together_across_rounds() {
    let projects = [
        make_project("a", "1.0.0", &[]),
        make_project("b", "1.0.0", &[]),
        make_project("c", "2.0.0", &[]),
        make_project("d", "1.0.0", &[("c", "workspace:~")]),
    ];
    let intents = [make_intent("one", &[("b", "minor")])];
    let versioning = VersioningSettings {
        fixed: vec![vec!["a".to_string(), "b".to_string()], vec!["a".to_string(), "c".to_string()]],
        ..VersioningSettings::default()
    };

    let plan = assemble(&projects, &intents, &Ledger::new(), Some(&versioning));
    assert_eq!(release(&plan, "a").version.next, "2.1.0");
    assert_eq!(release(&plan, "b").version.next, "1.1.0");
    assert_eq!(release(&plan, "c").version.next, "2.1.0");
    assert_eq!(release(&plan, "d").version.next, "1.0.1");
}

#[test]
fn large_epic_rejects_single_out_of_band_member_without_scanning_full_epic() {
    let mut projects = vec![make_project("lead", "11.0.0", &[])];
    for index in 0..200 {
        let version = if index == 150 { "5.0.0" } else { "1100.0.0" };
        projects.push(make_project(&format!("member-{index}"), version, &[]));
    }
    let intents = [make_intent("one", &[("member-150", "patch")])];
    let versioning = VersioningSettings {
        epics: vec![epic("lead", &["member-*"])],
        ..VersioningSettings::default()
    };

    let err = assemble_release_plan(
        &projects,
        std::path::Path::new("/ws"),
        &intents,
        &Ledger::new(),
        Some(&versioning),
        &AssembleReleasePlanOptions::default(),
    )
    .expect_err("out-of-band member must fail");
    let message = err.to_string();
    eprintln!("ERROR:\n{message}\n");
    assert!(message.contains("outside the band 1100-1199"));
}

#[test]
fn nested_epics_rebase_inner_members_when_outer_lead_joins_later() {
    let projects = [
        make_project("outer", "1.0.0", &[]),
        make_project("peer", "1.0.0", &[]),
        make_project("middle", "100.0.0", &[]),
        make_project("inner", "10000.0.0", &[]),
    ];
    let intents =
        [make_intent("one", &[("peer", "major"), ("middle", "major"), ("inner", "major")])];
    // Put inner epic first so a later outer rebase must re-visit it in the same round.
    let versioning = VersioningSettings {
        fixed: vec![vec!["peer".to_string(), "outer".to_string()]],
        epics: vec![epic("middle", &["inner"]), epic("outer", &["middle"])],
        ..VersioningSettings::default()
    };

    let plan = assemble(&projects, &intents, &Ledger::new(), Some(&versioning));
    assert_eq!(release(&plan, "outer").version.next, "2.0.0");
    assert_eq!(release(&plan, "middle").version.next, "200.0.0");
    assert_eq!(release(&plan, "inner").version.next, "20000.0.0");
}

#[test]
fn fixed_group_member_bumped_by_dependency_closes_group_before_version_check() {
    let projects = [
        make_project("a", "1.0.0", &[]),
        make_project("b", "1.0.1-alpha.0", &[("a", "workspace:*")]),
        make_project("c", "1.0.1-alpha.0", &[]),
        make_project("d", "1.0.0", &[("b", "workspace:^2.0.0-alpha.0")]),
    ];
    let intents =
        [make_intent("a-patch", &[("a", "patch")]), make_intent("c-major", &[("c", "major")])];
    let consumed = ledger(&[("c@1.0.1-alpha.0", &["c-major"])]);
    let versioning = VersioningSettings {
        fixed: vec![vec!["b".to_string(), "c".to_string()]],
        lanes: ["b", "c"]
            .into_iter()
            .map(|name| (name.to_string(), "alpha".to_string()))
            .collect(),
        ..VersioningSettings::default()
    };

    let plan = assemble(&projects, &intents, &consumed, Some(&versioning));
    assert_eq!(release(&plan, "b").version.next, "2.0.0-alpha.0");
    assert_eq!(release(&plan, "c").version.next, "2.0.0-alpha.0");
    let names = release_names(&plan);
    assert_eq!(names, vec!["a", "b", "c"]);
}
