use std::{
    collections::HashSet,
    hint::black_box,
    path::{
        Path,
        PathBuf,
    },
};

use criterion::{
    BenchmarkGroup,
    Criterion,
    measurement::WallTime,
};
use indexmap::IndexMap;
use pnpm_versioning::{
    AssembleReleasePlanOptions,
    ChangeIntent,
    DependencyField,
    IntentBumpType,
    Ledger,
    LedgerEntry,
    ManifestDependency,
    VersioningSettings,
    WorkspaceProject,
    assemble_release_plan,
};

const MONOREPO_PACKAGES: usize = 1_000;
const MONOREPO_INTENTS: usize = 500;
const CASCADE_CHAIN_LEN: usize = 50;

pub fn bench_versioning_plan(criterion: &mut Criterion) {
    let mut group = criterion.benchmark_group("versioning_plan");
    bench_monorepo(&mut group);
    bench_filtered_cascade(&mut group);
    bench_lanes_and_fixed(&mut group);
    group.finish();
}

fn bench_monorepo(group: &mut BenchmarkGroup<'_, WallTime>) {
    let (projects, intents, ledger) = monorepo_fixture();
    let opts = AssembleReleasePlanOptions::default();
    group.bench_function("assemble_1k_pkgs_500_intents", |bencher| {
        bencher.iter(|| {
            let plan = assemble_release_plan(
                black_box(&projects),
                Path::new("/ws"),
                black_box(&intents),
                black_box(&ledger),
                None,
                &opts,
            )
            .expect("plan assembles");
            black_box(plan.releases.len())
        });
    });
}

fn bench_filtered_cascade(group: &mut BenchmarkGroup<'_, WallTime>) {
    let (projects, intents) = filtered_cascade_fixture();
    let ledger = Ledger::new();
    let opts = AssembleReleasePlanOptions {
        filter: Some(HashSet::from(["pkg-0".to_string()])),
        ..AssembleReleasePlanOptions::default()
    };
    group.bench_function("assemble_filtered_cascade_1k_pkgs", |bencher| {
        bencher.iter(|| {
            let plan = assemble_release_plan(
                black_box(&projects),
                Path::new("/ws"),
                black_box(&intents),
                black_box(&ledger),
                None,
                &opts,
            )
            .expect("plan assembles");
            black_box(plan.releases.len())
        });
    });
}

fn bench_lanes_and_fixed(group: &mut BenchmarkGroup<'_, WallTime>) {
    let (projects, intents, ledger, settings) = lanes_and_fixed_fixture();
    let opts = AssembleReleasePlanOptions::default();
    group.bench_function("assemble_lanes_and_fixed_1k_pkgs", |bencher| {
        bencher.iter(|| {
            let plan = assemble_release_plan(
                black_box(&projects),
                Path::new("/ws"),
                black_box(&intents),
                black_box(&ledger),
                Some(&settings),
                &opts,
            )
            .expect("plan assembles");
            black_box(plan.releases.len())
        });
    });
}

fn make_project(index: usize, version: String, deps: Vec<(&str, &str)>) -> WorkspaceProject {
    let name = format!("pkg-{index}");
    WorkspaceProject {
        root_dir: PathBuf::from(format!("/ws/{name}")),
        name: Some(name),
        version: Some(version),
        prod_dependencies: deps
            .into_iter()
            .map(|(alias, spec)| ManifestDependency {
                field: DependencyField::Dependencies,
                alias: alias.to_string(),
                spec: spec.to_string(),
            })
            .collect(),
        private: false,
    }
}

fn monorepo_fixture() -> (Vec<WorkspaceProject>, Vec<ChangeIntent>, Ledger) {
    let projects = (0..MONOREPO_PACKAGES).map(monorepo_project).collect();
    let intents = (0..MONOREPO_INTENTS).map(monorepo_intent).collect();
    (projects, intents, Ledger::new())
}

fn monorepo_project(index: usize) -> WorkspaceProject {
    let mut project = make_project(index, "1.0.0".to_string(), Vec::new());
    if index == 0 {
        return project;
    }
    project.prod_dependencies.push(ManifestDependency {
        field: DependencyField::Dependencies,
        alias: format!("pkg-{}", index - 1),
        spec: "workspace:^".to_string(),
    });
    if index / 2 != index - 1 {
        project.prod_dependencies.push(ManifestDependency {
            field: DependencyField::Dependencies,
            alias: format!("pkg-{}", index / 2),
            spec: "workspace:*".to_string(),
        });
    }
    project
}

fn monorepo_intent(index: usize) -> ChangeIntent {
    let bump = if index.is_multiple_of(10) {
        IntentBumpType::Major
    } else if index.is_multiple_of(3) {
        IntentBumpType::Minor
    } else {
        IntentBumpType::Patch
    };
    let mut releases = IndexMap::new();
    releases.insert(format!("pkg-{}", (index * 2) % MONOREPO_PACKAGES), bump);
    releases.insert(format!("pkg-{}", (index * 3 + 1) % MONOREPO_PACKAGES), IntentBumpType::Patch);
    ChangeIntent {
        id: format!("intent-{index}"),
        file_path: PathBuf::from(format!("/ws/.changeset/intent-{index}.md")),
        releases,
        summary: format!("change {index}"),
    }
}

fn filtered_cascade_fixture() -> (Vec<WorkspaceProject>, Vec<ChangeIntent>) {
    let projects = (0..MONOREPO_PACKAGES)
        .map(|index| {
            let mut project = make_project(index, "1.0.0".to_string(), Vec::new());
            if index > 0 {
                project.prod_dependencies.push(ManifestDependency {
                    field: DependencyField::Dependencies,
                    alias: format!("pkg-{}", index - 1),
                    spec: "workspace:^".to_string(),
                });
            }
            project
        })
        .collect();

    let intents = (0..MONOREPO_INTENTS)
        .map(|index| {
            let target = if index < CASCADE_CHAIN_LEN {
                index
            } else {
                CASCADE_CHAIN_LEN + (index % (MONOREPO_PACKAGES - CASCADE_CHAIN_LEN))
            };
            let mut releases = IndexMap::new();
            releases.insert(format!("pkg-{target}"), IntentBumpType::Major);
            ChangeIntent {
                id: format!("cascade-{index}"),
                file_path: PathBuf::from(format!("/ws/.changeset/cascade-{index}.md")),
                releases,
                summary: format!("cascade {index}"),
            }
        })
        .collect();

    (projects, intents)
}

fn lanes_and_fixed_fixture()
-> (Vec<WorkspaceProject>, Vec<ChangeIntent>, Ledger, VersioningSettings) {
    let projects = (0..MONOREPO_PACKAGES).map(lane_project).collect();
    let lanes = (0..200)
        .map(|index| (format!("pkg-{index}"), "alpha".to_string()))
        .collect();
    let intents: Vec<ChangeIntent> = (0..MONOREPO_INTENTS).map(lane_intent).collect();
    let ledger = build_lane_ledger(&intents);
    let fixed = (0..10)
        .map(|group_idx| {
            let start = 200 + group_idx * 5;
            (start..start + 5)
                .map(|member| format!("pkg-{member}"))
                .collect()
        })
        .collect();
    let settings = VersioningSettings { lanes, fixed, ..VersioningSettings::default() };
    (projects, intents, ledger, settings)
}

fn lane_project(index: usize) -> WorkspaceProject {
    let version = if index < 200 { "1.1.0-alpha.2" } else { "1.0.0" };
    let mut project = make_project(index, version.to_string(), Vec::new());
    if index > 0 && !index.is_multiple_of(5) {
        project.prod_dependencies.push(ManifestDependency {
            field: DependencyField::Dependencies,
            alias: format!("pkg-{}", index - 1),
            spec: "workspace:*".to_string(),
        });
    }
    project
}

fn lane_intent(index: usize) -> ChangeIntent {
    let pkg_index = index % 400;
    let id = format!("lane-intent-{index}");
    let bump = if index.is_multiple_of(5) { IntentBumpType::Minor } else { IntentBumpType::Patch };
    let releases = IndexMap::from([(format!("pkg-{pkg_index}"), bump)]);
    ChangeIntent {
        file_path: PathBuf::from(format!("/ws/.changeset/{id}.md")),
        id,
        releases,
        summary: format!("lane {index}"),
    }
}

fn build_lane_ledger(intents: &[ChangeIntent]) -> Ledger {
    let mut ledger = Ledger::new();
    for (index, intent) in intents.iter().enumerate() {
        let pkg_index = index % 400;
        if pkg_index >= 200 || index % 2 != 0 {
            continue;
        }
        let key = format!("pkg-{pkg_index}@1.1.0-alpha.1");
        let entry = ledger
            .entry(key)
            .or_insert_with(|| LedgerEntry::Attributed {
                dir: format!("pkg-{pkg_index}"),
                intents: Vec::new(),
            });
        if let LedgerEntry::Attributed { intents: ids, .. } = entry {
            ids.push(intent.id.clone());
        }
    }
    ledger
}
