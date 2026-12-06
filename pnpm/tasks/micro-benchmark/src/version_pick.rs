//! Repeated range picks against one package's metadata, the way a resolve
//! picks the same package for many dependents. The newest releases are
//! deprecated, so every pick probes the deprecation status of the versions
//! it passes over before settling on the newest non-deprecated one. The
//! raw-fragment and file-backed [`PackageVersions`] shapes are measured
//! separately because a file-backed probe also pays a mirror read. A
//! second set picks under a lockfile-seeded preference table, where every
//! pick weighs the versions each preferred selector admits. The `first_*`
//! benchmarks time one pick on a packument no pick has seen yet, which also
//! pays for anything a packument computes once and reuses for later picks:
//! each runs on a clone of a packument that is never picked from itself.

use criterion::{
    BatchSize,
    Criterion,
    Throughput,
};
use pnpm_registry::{
    MirrorFile,
    Package,
    PackageVersions,
};
use pnpm_resolving_npm_resolver::{
    PickPackageFromMetaOptions,
    PickVersionByVersionRangeOptions,
    RegistryPackageSpec,
    RegistryPackageSpecType,
    pick_lowest_version_by_version_range,
    pick_package_from_meta,
    pick_version_by_version_range,
};
use pnpm_resolving_resolver_base::{
    VersionSelectorEntry,
    VersionSelectorType,
    VersionSelectors,
};
use std::{
    hint::black_box,
    io::Write,
};

const RELEASE_COUNT: usize = 1_000;
const FIRST_DEPRECATED: usize = 901;
const RANGE_COUNT: usize = 32;

/// Shape of the packument the preference benchmarks pick from: many
/// majors with dense stable releases plus a nightly prerelease channel,
/// the way long-lived packages accumulate thousands of versions.
const PREFERRED_MAJOR_COUNT: u64 = 20;
const PREFERRED_MINOR_COUNT: u64 = 10;
const PREFERRED_PATCH_COUNT: u64 = 10;
const PREFERRED_NIGHTLY_COUNT: u64 = 1_000;
/// Manifest ranges other dependents declare for the package, each a
/// `range` selector in the lockfile-seeded preference table.
const PREFERRED_MANIFEST_RANGE_COUNT: u64 = 24;

pub fn bench_version_pick(criterion: &mut Criterion) {
    bench_unpreferred_picks(criterion);
    bench_preferred_picks(criterion);
}

fn bench_unpreferred_picks(criterion: &mut Criterion) {
    let specs = range_specs();
    let opts = PickPackageFromMetaOptions::default();
    let mut group = criterion.benchmark_group("version_pick");
    group.throughput(Throughput::Elements(RANGE_COUNT as u64));
    for (name, file_backed) in [("repeated_ranges_raw", false), ("repeated_ranges_file", true)] {
        let meta = synthetic_package(file_backed);
        group.bench_function(name, |bencher| {
            bencher.iter(|| pick_every_range(&meta, &specs, &opts));
        });
    }
    let meta = synthetic_package(false);
    let lowest_opts = PickVersionByVersionRangeOptions {
        meta: &meta,
        version_range: "*",
        preferred_version_selectors: None,
        published_by: None,
    };
    group.throughput(Throughput::Elements(1));
    group.bench_function("wildcard_lowest", |bencher| {
        bencher.iter(|| pick_lowest_version_by_version_range(black_box(&lowest_opts)));
    });
    let never_picked = synthetic_package(false);
    group.bench_function("first_range", |bencher| {
        bencher.iter_batched_ref(
            || never_picked.clone(),
            |unpicked| pick_every_range(unpicked, &specs[..1], &opts),
            BatchSize::SmallInput,
        );
    });
    group.finish();
}

fn pick_every_range(
    meta: &Package,
    specs: &[RegistryPackageSpec],
    opts: &PickPackageFromMetaOptions,
) {
    for spec in specs {
        let picked =
            pick_package_from_meta(pick_version_by_version_range, opts, black_box(meta), spec)
                .unwrap()
                .expect("a non-deprecated release satisfies every range");
        assert_eq!(picked.version.to_string(), "1.0.900");
        black_box(picked);
    }
}

fn range_specs() -> Vec<RegistryPackageSpec> {
    (0..RANGE_COUNT)
        .map(|index| RegistryPackageSpec {
            name: "probe".into(),
            fetch_spec: format!("<=1.0.{}", RELEASE_COUNT - 1 - index),
            spec_type: RegistryPackageSpecType::Range,
            revision: None,
            normalized_bare_specifier: None,
        })
        .collect()
}

fn synthetic_package(file_backed: bool) -> Package {
    let mut releases = serde_json::Map::new();
    let mut fragments = Vec::new();
    let mut spans = Vec::new();
    for index in 0..RELEASE_COUNT {
        let version = format!("1.0.{index}");
        let deprecated = if index >= FIRST_DEPRECATED {
            serde_json::json!("use 2.x")
        } else {
            serde_json::json!(false)
        };
        let release = serde_json::json!({
            "name": "probe",
            "version": version,
            "deprecated": deprecated,
            "dist": { "tarball": "https://registry.example/probe.tgz" },
            "description": "x".repeat(2048),
        });
        let json = serde_json::to_vec(&release).unwrap();
        let len = u32::try_from(json.len()).expect("fragment length fits u32");
        spans.push((version.clone(), fragments.len() as u64, len));
        fragments.extend(json);
        releases.insert(version, release);
    }
    let mut package: Package = serde_json::from_value(serde_json::json!({
        "name": "probe",
        "dist-tags": { "latest": format!("1.0.{}", RELEASE_COUNT - 1) },
        "versions": releases,
    }))
    .unwrap();
    if file_backed {
        let mut file = tempfile::tempfile().unwrap();
        file.write_all(&fragments).unwrap();
        let mirror = MirrorFile::try_hold(file, usize::MAX).unwrap();
        package.versions = PackageVersions::from_file_spans(&mirror, spans);
    }
    package
}

/// Range picks biased by a lockfile-seeded preference table: lockfile pins
/// as `version` selectors, the ranges other dependents declare as `range`
/// selectors, and the `latest` tag. Every pick weighs the versions each
/// selector admits before choosing within the heaviest group, so the cost
/// grows with both the release count and the selector count.
fn bench_preferred_picks(criterion: &mut Criterion) {
    let meta = preferred_package();
    let selectors = preferred_selectors();
    let specs = preferred_range_specs();
    let opts = PickPackageFromMetaOptions {
        preferred_version_selectors: Some(&selectors),
        ..PickPackageFromMetaOptions::default()
    };
    let mut group = criterion.benchmark_group("version_pick");
    group.throughput(Throughput::Elements(specs.len() as u64));
    group.bench_function("preferred_ranges_highest", |bencher| {
        bencher.iter(|| pick_every_preferred_range(&meta, &specs, &opts));
    });
    let never_picked = preferred_package();
    group.throughput(Throughput::Elements(1));
    group.bench_function("first_preferred_range", |bencher| {
        bencher.iter_batched_ref(
            || never_picked.clone(),
            |unpicked| pick_every_preferred_range(unpicked, &specs[..1], &opts),
            BatchSize::SmallInput,
        );
    });
    group.throughput(Throughput::Elements(specs.len() as u64));
    group.bench_function("preferred_ranges_lowest", |bencher| {
        bencher.iter(|| {
            for spec in &specs {
                let picked =
                    pick_lowest_version_by_version_range(&PickVersionByVersionRangeOptions {
                        meta: black_box(&meta),
                        version_range: &spec.fetch_spec,
                        preferred_version_selectors: Some(&selectors),
                        published_by: None,
                    })
                    .expect("a stable release satisfies every range");
                black_box(picked);
            }
        });
    });
    group.finish();
}

fn pick_every_preferred_range(
    meta: &Package,
    specs: &[RegistryPackageSpec],
    opts: &PickPackageFromMetaOptions,
) {
    for spec in specs {
        let picked =
            pick_package_from_meta(pick_version_by_version_range, opts, black_box(meta), spec)
                .unwrap()
                .expect("a stable release satisfies every range");
        black_box(picked);
    }
}

/// Caret and tilde ranges over every major but the newest, so no pick can
/// take the `latest` shortcut.
fn preferred_range_specs() -> Vec<RegistryPackageSpec> {
    (1..PREFERRED_MAJOR_COUNT)
        .flat_map(|major| [format!("^{major}.2.0"), format!("~{major}.5.0")])
        .map(|fetch_spec| RegistryPackageSpec {
            name: "preferred".into(),
            fetch_spec,
            spec_type: RegistryPackageSpecType::Range,
            revision: None,
            normalized_bare_specifier: None,
        })
        .collect()
}

fn preferred_selectors() -> VersionSelectors {
    let manifest_ranges = (0..PREFERRED_MANIFEST_RANGE_COUNT).map(|index| {
        let major = index / 2 + 1;
        let minor = (index % 2) * 4;
        (format!("^{major}.{minor}.0"), VersionSelectorType::Range)
    });
    let lockfile_pins = ["3.4.5", "7.1.2", "11.0.9", "15.8.8"]
        .into_iter()
        .map(|version| (version.to_string(), VersionSelectorType::Version));
    manifest_ranges
        .chain(lockfile_pins)
        .chain([("latest".to_string(), VersionSelectorType::Tag)])
        .map(|(selector, selector_type)| (selector, VersionSelectorEntry::Plain(selector_type)))
        .collect()
}

fn preferred_package() -> Package {
    let stable = (1..=PREFERRED_MAJOR_COUNT).flat_map(|major| {
        (0..PREFERRED_MINOR_COUNT).flat_map(move |minor| {
            (0..PREFERRED_PATCH_COUNT).map(move |patch| format!("{major}.{minor}.{patch}"))
        })
    });
    let next_major = PREFERRED_MAJOR_COUNT + 1;
    let nightly = (0..PREFERRED_NIGHTLY_COUNT).map(|build| {
        format!("{next_major}.0.0-dev.{}", 20_240_101 + build)
    });
    let releases = stable
        .chain(nightly)
        .map(|version| {
            let release = serde_json::json!({
                "name": "preferred",
                "version": version,
                "dist": { "tarball": "https://registry.example/preferred.tgz" },
            });
            (version, release)
        })
        .collect::<serde_json::Map<_, _>>();
    let latest = format!(
        "{PREFERRED_MAJOR_COUNT}.{}.{}",
        PREFERRED_MINOR_COUNT - 1,
        PREFERRED_PATCH_COUNT - 1,
    );
    serde_json::from_value(serde_json::json!({
        "name": "preferred",
        "dist-tags": { "latest": latest, "next": format!("{next_major}.0.0-dev.20240101") },
        "versions": releases,
    }))
    .unwrap()
}
