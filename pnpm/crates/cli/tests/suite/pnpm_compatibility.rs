pub use _utils::*;

use crate::_utils;

use assert_cmd::prelude::*;
use command_extra::CommandExtra;
use pipe_trait::Pipe;
use pnpm_testing_utils_registry::{
    bin::{
        AddMockedRegistry,
        CommandTempCwd,
    },
    fs::get_all_files,
    registry::RecordedRequest,
};
use pretty_assertions::assert_eq;
use serde_json::json;
use std::fs;

#[test]
fn store_usable_by_pnpm_offline() {
    let CommandTempCwd {
        pacquet,
        pnpm,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    eprintln!("Creating package.json...");
    let manifest_path = workspace.join("package.json");
    let package_json_content = serde_json::json!({
        "dependencies": {
            "@pnpm.e2e/hello-world-js-bin-parent": "1.0.0",
        },
    });
    fs::write(manifest_path, package_json_content.to_string()).expect("write to package.json");

    eprintln!("Using pacquet to populate the store...");
    pacquet
        .with_arg("install")
        .assert()
        .success();
    fs::remove_dir_all(workspace.join("node_modules")).expect("delete node_modules");

    eprintln!("pnpm install --offline --ignore-scripts");
    pnpm.with_args(["install", "--offline", "--ignore-scripts"])
        .assert()
        .success();

    drop((root, mock_instance));
}

#[test]
fn same_file_structure() {
    let CommandTempCwd {
        pacquet,
        pnpm,
        root,
        workspace,
        npmrc_info,
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { store_dir, mock_instance, .. } = npmrc_info;

    let modules_dir = workspace.join("node_modules");
    // Cleanup also drops `pnpm-lock.yaml` because the fresh-lockfile
    // install path writes one, and leaving it would let pnpm's second
    // install pick a different code path (frozen-with-existing-lockfile)
    // than pacquet's first install (fresh), which the
    // `.pnpm-needs-build-marker` artifact in the GVS store difference
    // would surface as a spurious diff here.
    let lockfile_path = workspace.join("pnpm-lock.yaml");
    let cleanup = || {
        eprintln!("Cleaning up...");
        fs::remove_dir_all(&store_dir).expect("delete store dir");
        fs::remove_dir_all(&modules_dir).expect("delete node_modules");
        let _ = fs::remove_file(&lockfile_path);
    };

    eprintln!("Creating package.json...");
    let manifest_path = workspace.join("package.json");
    let package_json_content = serde_json::json!({
        "dependencies": {
            "@pnpm.e2e/hello-world-js-bin-parent": "1.0.0",
        },
    });
    fs::write(manifest_path, package_json_content.to_string()).expect("write to package.json");

    // Materialized packages and project registrations are outside the shared CAFS format.
    let normalize = |files: Vec<String>| -> Vec<String> {
        files
            .into_iter()
            .filter(|path| !path.starts_with("v11/projects/"))
            .filter(|path| !path.starts_with("v11/links/"))
            .filter(|path| !path.starts_with("v11/dir-clone-cache/"))
            // SQLite WAL sidecars exist only while a connection holds the
            // journal open. Their presence at compare-time depends on timing.
            .filter(|path| path != "v11/index.db-wal" && path != "v11/index.db-shm")
            .collect()
    };

    eprintln!("Installing with pacquet...");
    pacquet
        .with_arg("install")
        .assert()
        .success();
    let pacquet_store_files = normalize(get_all_files(&store_dir));

    cleanup();

    eprintln!("Installing with pnpm...");
    pnpm.with_args(["install", "--ignore-scripts"])
        .assert()
        .success();
    let pnpm_store_files = normalize(get_all_files(&store_dir));

    cleanup();

    eprintln!("Produce the same store dir structure");
    assert_eq!(&pacquet_store_files, &pnpm_store_files);

    drop((root, mock_instance));
}

// Both pnpm and pacquet write `index.db` values as msgpackr
// records (pnpm via `Packr({useRecords: true})`, pacquet via
// `encode_package_files_index`). `StoreIndex::get` decodes both through
// the shared transcoder, so this test just asserts the two tools'
// decoded `PackageFilesIndex` shapes match for the same install, not
// byte-identical rows, because `HashMap` iteration order can differ
// from msgpackr's, but the post-decode structs compare equal.
#[test]
fn same_index_file_contents() {
    let CommandTempCwd {
        pacquet,
        pnpm,
        root,
        workspace,
        npmrc_info,
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { store_dir, mock_instance, .. } = npmrc_info;

    let modules_dir = workspace.join("node_modules");
    // Cleanup also drops `pnpm-lock.yaml` so pnpm doesn't pick a
    // different install code path than pacquet on the second leg;
    // see the matching note in `same_file_structure`.
    let lockfile_path = workspace.join("pnpm-lock.yaml");
    let cleanup = || {
        eprintln!("Cleaning up...");
        fs::remove_dir_all(&store_dir).expect("delete store dir");
        fs::remove_dir_all(&modules_dir).expect("delete node_modules");
        let _ = fs::remove_file(&lockfile_path);
    };

    eprintln!("Creating package.json...");
    let manifest_path = workspace.join("package.json");
    let package_json_content = serde_json::json!({
        "dependencies": {
            "@pnpm.e2e/hello-world-js-bin-parent": "1.0.0",
        },
    });
    fs::write(manifest_path, package_json_content.to_string()).expect("write to package.json");

    eprintln!("Installing with pacquet...");
    pacquet
        .with_arg("install")
        .assert()
        .success();
    let new_index_file_contents = store_dir
        .pipe_as_ref(index_file_contents)
        .pipe(serde_json::to_value)
        .expect("serialize the new pnpm index file contents");

    cleanup();

    eprintln!("Installing with pnpm...");
    pnpm.with_args(["install", "--ignore-scripts"])
        .assert()
        .success();
    let reference_index_file_contents = store_dir
        .pipe_as_ref(index_file_contents)
        .pipe(serde_json::to_value)
        .expect("serialize the reference pnpm index file contents");

    cleanup();

    eprintln!("Produce the same store dir structure");
    assert_eq!(&new_index_file_contents, &reference_index_file_contents);

    drop((root, mock_instance));
}

// Regression: pacquet-written `index.db` rows must remain readable
// by pnpm's msgpackr-based reader. Pacquet writes
// msgpackr-records via `encode_package_files_index`; this test guards
// against regressing to the `rmp_serde::to_vec_named` plain-map
// encoding.
//
// Why that regression would be silent without this test: pnpm's
// `Packr({useRecords: true, moreTypes: true}).unpack(...)` decodes
// every plain msgpack map (at any nesting level) as a JS `Map`,
// records are the escape hatch that says "this one's a plain object".
// A plain-map-encoded row would come back as a top-level `Map`,
// `pkgIndex.files` (property access) would be `undefined`, and pnpm's
// `for (const [f, fstat] of pkgIndex.files)` would throw
// `files is not iterable`, surfacing as `ERR_PNPM_READ_FROM_STORE`.
//
// The flow below reproduces the benchmark's path: pacquet populates
// the store, `node_modules` is wiped, then pnpm installs against the
// same store. Leaving the store intact (unlike `same_file_structure`
// and `same_index_file_contents`, which clean it between the pacquet
// and pnpm halves) is what makes pnpm actually *read* pacquet's
// rows.
#[test]
fn pnpm_reads_pacquet_written_rows() {
    let CommandTempCwd {
        pacquet,
        pnpm,
        root,
        workspace,
        npmrc_info,
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    eprintln!("Creating package.json...");
    let manifest_path = workspace.join("package.json");
    let package_json_content = serde_json::json!({
        "dependencies": {
            "@pnpm.e2e/hello-world-js-bin-parent": "1.0.0",
        },
    });
    fs::write(manifest_path, package_json_content.to_string()).expect("write to package.json");

    eprintln!("pacquet install (populates store with msgpackr records)...");
    pacquet
        .with_arg("install")
        .assert()
        .success();

    eprintln!("Removing node_modules; store is kept so pnpm has to read pacquet's rows...");
    fs::remove_dir_all(workspace.join("node_modules")).expect("delete node_modules");

    eprintln!("pnpm install --ignore-scripts (reads pacquet's index.db rows)...");
    pnpm.with_args(["install", "--ignore-scripts"])
        .assert()
        .success();

    drop((root, mock_instance));
}

/// Filter a full store-dir listing down to the GVS slot subtree.
///
/// pnpm writes GVS slots under `v11/links/<scope>/<name>/<version>/<hash>/...`
/// because it appends `STORE_VERSION` (`"v11"`) to the user-configured
/// `storeDir`.
/// Pacquet's [`StoreDir::links`](../../../../store-dir/src/store_dir.rs)
/// puts them at `links/<scope>/<name>/<version>/<hash>/...`; one level
/// shallower. Both prefixes pass through unmodified, so when the two
/// path sets are diffed in `assert_eq!` the prefix divergence shows up
/// alongside any inner-shape disagreement instead of being silently
/// normalized away.
fn gvs_paths_only(files: Vec<String>) -> Vec<String> {
    files
        .into_iter()
        .filter(|path| path.starts_with("links/") || path.starts_with("v11/links/"))
        .collect()
}

/// Run pnpm-then-pacquet against a shared workspace and compare the
/// GVS slot trees they each materialize. Pnpm runs first so the
/// lockfile exists before pacquet starts, pacquet's GVS write path
/// is gated on `frozen_lockfile && enable_global_virtual_store` (see
/// `package-manager/src/install.rs:299` and the
/// [`VirtualStoreLayout::legacy`](../../../../package-manager/src/virtual_store_layout.rs)
/// docstring), so a fresh install with no lockfile would silently fall
/// through to the project-local layout and the test would pass for the
/// wrong reason.
///
/// Caller passes `pnpm_extra_args` so individual tests can add things
/// like `--ignore-scripts` without hard-coding it here. The store and
/// `node_modules` are wiped between the two installs so pacquet writes
/// the slot tree from scratch rather than reading pnpm's leftovers.
fn install_then_compare_gvs(
    pnpm: std::process::Command,
    pacquet: std::process::Command,
    store_dir: &std::path::Path,
    modules_dir: &std::path::Path,
    pnpm_extra_args: &[&str],
) {
    let mut pnpm_args = vec!["install"];
    pnpm_args.extend_from_slice(pnpm_extra_args);
    eprintln!("Installing with pnpm (writes lockfile + pnpm-side GVS slots)...");
    pnpm.with_args(pnpm_args)
        .assert()
        .success();
    let pnpm_gvs_paths = gvs_paths_only(get_all_files(store_dir));
    assert!(
        !pnpm_gvs_paths.is_empty(),
        "pnpm must have written GVS slots; got nothing matching v11/links/ or links/",
    );

    eprintln!("Wiping store + node_modules (keeping lockfile so pacquet runs in frozen mode)...");
    fs::remove_dir_all(store_dir).expect("delete store dir");
    fs::remove_dir_all(modules_dir).expect("delete node_modules");

    let pacquet_dir = pacquet
        .get_current_dir()
        .expect("pacquet command working dir")
        .to_path_buf();
    eprintln!("Converting pnpm's v9 lockfile to v13 before frozen GVS install...");
    pnpm_in(&pacquet_dir)
        .with_args([
            "install",
            "--lockfile-only",
            "--no-frozen-lockfile",
            "--config.add-missing-peer-types=false",
        ])
        .assert()
        .success();

    eprintln!("Installing with pacquet --frozen-lockfile (writes pacquet-side GVS slots)...");
    pacquet
        .with_args(["install", "--frozen-lockfile", "--config.add-missing-peer-types=false"])
        .assert()
        .success();
    let pacquet_gvs_paths = gvs_paths_only(get_all_files(store_dir));

    eprintln!("Comparing GVS layouts (pnpm on the right, pacquet on the left)...");
    assert_eq!(&pacquet_gvs_paths, &pnpm_gvs_paths);
}

/// A bin-free graph shares its slots across shim formats. Without approved
/// builds, the graph hashes independently of the host engine.
#[test]
fn same_global_virtual_store_layout_pure_js() {
    let CommandTempCwd {
        pacquet,
        pnpm,
        root,
        workspace,
        npmrc_info,
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { store_dir, mock_instance, .. } = npmrc_info;

    enable_gvs_in_workspace_yaml(&workspace, "");

    eprintln!("Creating package.json...");
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "dependencies": {
                "@pnpm.e2e/pkg-with-1-dep": "100.0.0",
            },
        })
        .to_string(),
    )
    .expect("write package.json");

    install_then_compare_gvs(
        pnpm,
        pacquet,
        &store_dir,
        &workspace.join("node_modules"),
        &["--ignore-scripts"],
    );

    drop((root, mock_instance));
}

/// Diamond GVS parity: the root depends on both `pkg-with-1-dep` and
/// `parent-of-pkg-with-1-dep`, and `parent-of-pkg-with-1-dep` itself
/// depends on `pkg-with-1-dep`. So `pkg-with-1-dep` is reachable
/// through two paths from the root, and `calc_dep_graph_hash` must
/// hit its memoization cache on the second visit, if the cache key
/// or the hash payload disagreed between pnpm and pacquet, the
/// `pkg-with-1-dep` slot would land at one path on pnpm and another
/// on pacquet. Mirrors the cache-correctness guarantee that the unit
/// test [`diamond_graph_resolves_consistently`](../../../../graph-hasher/src/dep_state.rs)
/// already covers in isolation, here exercised through the full
/// install pipeline.
#[test]
fn same_global_virtual_store_layout_diamond() {
    let CommandTempCwd {
        pacquet,
        pnpm,
        root,
        workspace,
        npmrc_info,
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { store_dir, mock_instance, .. } = npmrc_info;

    enable_gvs_in_workspace_yaml(&workspace, "");

    eprintln!("Creating package.json...");
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "dependencies": {
                "@pnpm.e2e/pkg-with-1-dep": "100.0.0",
                "@pnpm.e2e/parent-of-pkg-with-1-dep": "1.0.0",
            },
        })
        .to_string(),
    )
    .expect("write package.json");

    install_then_compare_gvs(
        pnpm,
        pacquet,
        &store_dir,
        &workspace.join("node_modules"),
        &["--ignore-scripts"],
    );

    drop((root, mock_instance));
}

fn is_tarball_request_path(path: &str) -> bool {
    path.ends_with(".tgz")
        || path
            .strip_prefix('/')
            .and_then(|rest| {
                rest.strip_prefix('@')
                    .unwrap_or(rest)
                    .split_once('@')
            })
            .is_some()
}

fn format_recorded_request(req: RecordedRequest) -> String {
    let RecordedRequest {
        method,
        path,
        accept,
        if_none_match,
        if_modified_since,
        status,
        ..
    } = req;
    let path = path.strip_prefix("/npm").unwrap_or(&path);
    if is_tarball_request_path(path) {
        return format!("{method} {path} {status}");
    }
    let is_abbreviated = accept
        .as_deref()
        .is_some_and(|header| header.starts_with("application/vnd.npm.install-v1+json"));
    let doc = if is_abbreviated { "abbreviated" } else { "full" };
    let etag = if_none_match
        .map(|val| format!(" etag={val}"))
        .unwrap_or_default();
    let since = if if_modified_since.is_some() { " since" } else { "" };
    format!("{method} {path} {doc}{etag}{since} {status}")
}

fn run_four_install_modes_with_request_logs() -> Vec<Vec<String>> {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_recording_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    fs::write(
        workspace.join("package.json"),
        json!({
            "name": "root",
            "version": "1.0.0",
            "dependencies": {
                "@pnpm.e2e/pkg-with-1-dep": "100.0.0",
                "@pnpm.e2e/hello-world-js-bin-parent": "1.0.0",
            }
        })
        .to_string(),
    )
    .expect("write package.json");

    let invoke = |args: &[&str]| {
        pnpm_in(&workspace)
            .with_args(args)
            .assert()
            .success();
        let mut requests: Vec<String> = mock_instance
            .take_requests()
            .into_iter()
            .map(format_recorded_request)
            .collect();
        requests.sort();
        requests
    };

    // 1. Cold install: fetches packuments and tarballs.
    let cold = invoke(&["install", "--no-frozen-lockfile", "--ignore-scripts"]);
    // 2. Repeat install over populated node_modules + lockfile: 0 requests.
    let repeat = invoke(&["install", "--no-frozen-lockfile", "--ignore-scripts"]);
    // 3. Frozen install with warm store after wiping node_modules: 0 requests.
    fs::remove_dir_all(workspace.join("node_modules")).expect("remove node_modules");
    let frozen_warm = invoke(&["install", "--frozen-lockfile", "--ignore-scripts"]);
    // 4. Fresh resolution with warm store and fresh metadata cache: 0 requests.
    fs::remove_dir_all(workspace.join("node_modules")).expect("remove node_modules");
    fs::remove_file(workspace.join("pnpm-lock.yaml")).expect("remove pnpm-lock.yaml");
    let warm_reresolve = invoke(&["install", "--no-frozen-lockfile", "--ignore-scripts"]);

    drop((root, mock_instance));
    vec![cold, repeat, frozen_warm, warm_reresolve]
}

#[test]
fn registry_request_logs_across_install_modes() {
    let pacquet_logs = run_four_install_modes_with_request_logs();
    let cold_paths: Vec<&str> = pacquet_logs[0]
        .iter()
        .map(|line| line.split_whitespace())
        .filter_map(|mut parts| parts.nth(1))
        .collect();
    assert!(
        cold_paths
            .iter()
            .any(|path| !is_tarball_request_path(path)),
        "cold install must fetch packuments: {:?}",
        pacquet_logs[0],
    );
    assert!(
        cold_paths.iter().any(|path| is_tarball_request_path(path)),
        "cold install must fetch tarballs: {:?}",
        pacquet_logs[0],
    );
    assert_eq!(
        pacquet_logs[1],
        Vec::<String>::new(),
        "repeat install must make no registry requests",
    );
    assert_eq!(
        pacquet_logs[2],
        Vec::<String>::new(),
        "frozen install with warm store must make no registry requests",
    );
    assert_eq!(
        pacquet_logs[3],
        Vec::<String>::new(),
        "warm re-resolution with fresh metadata cache must make no registry requests",
    );
}
