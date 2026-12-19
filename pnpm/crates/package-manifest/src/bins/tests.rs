use std::collections::{
    BTreeMap,
    HashMap,
};

use serde_json::json;
use tempfile::tempdir;

use super::{
    MAX_PRECALCULATED_BINS,
    PackageBin,
    ScriptRuntime,
    normalize_package_relative_path,
    parse_shebang_from_bytes,
    resolve_package_bins,
    serialize_precalculated_bins,
    verify_package_bins,
};

#[test]
fn script_runtime_is_shell_safe_matches_bin_validation() {
    let no_warnings = ScriptRuntime { prog: Some("node".into()), args: " --no-warnings".into() };
    assert!(no_warnings.is_shell_safe());
    assert!(ScriptRuntime { prog: None, args: String::new() }.is_shell_safe());
    let prog_injection = ScriptRuntime { prog: Some("$(touch pwned)".into()), args: String::new() };
    assert!(!prog_injection.is_shell_safe());
    let args_injection =
        ScriptRuntime { prog: Some("node".into()), args: " && touch pwned".into() };
    assert!(!args_injection.is_shell_safe());
    assert!(!ScriptRuntime { prog: None, args: " && touch pwned".into() }.is_shell_safe());
    assert!(!ScriptRuntime { prog: Some("-node".into()), args: String::new() }.is_shell_safe());
}

#[test]
fn resolves_string_bin_and_shebang_runtime() {
    let manifest = json!({
        "name": "@scope/cli-tool",
        "version": "1.0.0",
        "bin": "./bin/cli.js",
    });
    let mut archive_files = BTreeMap::new();
    archive_files.insert(
        "bin/cli.js".to_string(),
        parse_shebang_from_bytes(b"#!/usr/bin/env -S node --no-warnings\nconsole.log(1);\n"),
    );

    let bins = resolve_package_bins(&manifest, &archive_files).expect("bins should resolve");
    assert_eq!(bins.len(), 1);
    let entry = bins.get("cli-tool").expect("unscoped bin name");
    assert_eq!(entry.path, "bin/cli.js");
    assert_eq!(entry.prog.as_deref(), Some("node"));
    assert_eq!(entry.args, " --no-warnings");
}

#[test]
fn resolves_directories_bin_and_extension_fallback() {
    let manifest = json!({
        "name": "dir-bins",
        "version": "1.0.0",
        "directories": { "bin": "./bin" },
    });
    let mut archive_files = BTreeMap::new();
    archive_files.insert(
        "bin/alpha.JS".to_string(),
        parse_shebang_from_bytes(b"console.log(1);\n"),
    );
    archive_files.insert(
        "bin/sub/beta".to_string(),
        parse_shebang_from_bytes(b"#!/bin/sh\necho hi\n"),
    );
    archive_files.insert("bin/.hidden/nested".to_string(), None);
    archive_files.insert("bin/.gitkeep".to_string(), None);
    archive_files.insert("lib/ignored.js".to_string(), None);

    let bins = resolve_package_bins(&manifest, &archive_files).expect("bins should resolve");
    assert_eq!(bins.len(), 2);
    assert_eq!(
        bins.get("alpha.JS"),
        Some(&PackageBin {
            path: "bin/alpha.JS".to_string(),
            prog: Some("node".to_string()),
            args: String::new(),
        }),
    );
    assert_eq!(
        bins.get("beta"),
        Some(&PackageBin {
            path: "bin/sub/beta".to_string(),
            prog: Some("/bin/sh".to_string()),
            args: String::new(),
        }),
    );
}

#[test]
fn returns_none_when_declared_bin_target_is_missing_from_archive() {
    let manifest = json!({
        "name": "missing-target",
        "version": "1.0.0",
        "bin": "./dist/cli.js",
    });
    let archive_files = BTreeMap::new();
    assert_eq!(resolve_package_bins(&manifest, &archive_files), None);
}

#[test]
fn returns_none_when_bin_path_escapes_package_root() {
    for raw in ["../outside.js", r"..\outside.js", r"C:\outside.js", r"bin\cli.js", "/abs/cli.js"] {
        assert_eq!(normalize_package_relative_path(raw), None, "expected {raw:?} to be rejected");
        let manifest = json!({
            "name": "escape-target",
            "version": "1.0.0",
            "bin": raw,
        });
        let archive_files = BTreeMap::new();
        assert_eq!(resolve_package_bins(&manifest, &archive_files), None);
    }
}

#[test]
fn shebang_env_prefix_requires_word_boundary() {
    let runtime =
        parse_shebang_from_bytes(b"#!/usr/bin/envsubst --flag\n").expect("shebang should parse");
    assert_eq!(runtime.prog.as_deref(), Some("/usr/bin/envsubst"));
    assert_eq!(runtime.args, " --flag");
}

#[test]
fn shebang_env_split_string_option_accepts_attached_interpreter() {
    let runtime = parse_shebang_from_bytes(b"#!/usr/bin/env -Snode --no-warnings\n")
        .expect("shebang should parse");
    assert_eq!(runtime.prog.as_deref(), Some("node"));
    assert_eq!(runtime.args, " --no-warnings");

    let runtime =
        parse_shebang_from_bytes(b"#!/usr/bin/env -Snode\n").expect("shebang should parse");
    assert_eq!(runtime.prog.as_deref(), Some("node"));
    assert_eq!(runtime.args, "");
}

#[test]
fn verify_package_bins_checks_manifest_and_file_set() {
    let dir = tempdir().expect("tempdir");
    let pkg_path = dir.path().join("pkg.json");
    let cli_path = dir.path().join("cli.js");
    std::fs::write(&pkg_path, br#"{"name":"cli-tool"}"#).expect("write pkg");
    std::fs::write(&cli_path, b"#!/usr/bin/env -S node --no-warnings\nconsole.log(1);\n")
        .expect("write cli");

    let manifest = json!({
        "name": "cli-tool",
        "version": "1.0.0",
        "bin": { "cli": "./bin/cli.js" },
    });
    let files = HashMap::from([
        ("package.json".to_string(), pkg_path),
        ("bin/cli.js".to_string(), cli_path),
    ]);
    let matching = BTreeMap::from([(
        "cli".to_string(),
        PackageBin {
            path: "bin/cli.js".to_string(),
            prog: Some("node".to_string()),
            args: " --no-warnings".to_string(),
        },
    )]);
    assert!(verify_package_bins(&matching, &manifest, &files));

    let wrong_prog = BTreeMap::from([(
        "cli".to_string(),
        PackageBin {
            path: "bin/cli.js".to_string(),
            prog: Some("sh".to_string()),
            args: " --no-warnings".to_string(),
        },
    )]);
    assert!(!verify_package_bins(&wrong_prog, &manifest, &files));

    let wrong_args = BTreeMap::from([(
        "cli".to_string(),
        PackageBin {
            path: "bin/cli.js".to_string(),
            prog: Some("node".to_string()),
            args: " --inspect".to_string(),
        },
    )]);
    assert!(!verify_package_bins(&wrong_args, &manifest, &files));

    let wrong_path = BTreeMap::from([(
        "cli".to_string(),
        PackageBin {
            path: "package.json".to_string(),
            prog: Some("node".to_string()),
            args: String::new(),
        },
    )]);
    assert!(!verify_package_bins(&wrong_path, &manifest, &files));

    let extra_bin = BTreeMap::from([
        (
            "cli".to_string(),
            PackageBin {
                path: "bin/cli.js".to_string(),
                prog: Some("node".to_string()),
                args: " --no-warnings".to_string(),
            },
        ),
        (
            "injected".to_string(),
            PackageBin {
                path: "bin/cli.js".to_string(),
                prog: Some("node".to_string()),
                args: " --no-warnings".to_string(),
            },
        ),
    ]);
    assert!(!verify_package_bins(&extra_bin, &manifest, &files));
}

#[test]
fn caps_precalculated_bins_count_and_serialized_size() {
    let manifest = json!({
        "name": "many-bins",
        "version": "1.0.0",
        "directories": { "bin": "./bin" },
    });
    let mut at_limit = BTreeMap::new();
    for index in 0..MAX_PRECALCULATED_BINS {
        at_limit.insert(format!("bin/cmd-{index}.js"), None);
    }
    let resolved = resolve_package_bins(&manifest, &at_limit).expect("64 bins should fit budget");
    assert_eq!(resolved.len(), MAX_PRECALCULATED_BINS);
    assert!(serialize_precalculated_bins(&resolved).is_some());

    let mut over_count = at_limit;
    over_count.insert(format!("bin/cmd-{MAX_PRECALCULATED_BINS}.js"), None);
    assert_eq!(resolve_package_bins(&manifest, &over_count), None);

    let long_subpath = "sub/".repeat(60);
    let mut over_bytes = BTreeMap::new();
    for index in 0..40 {
        over_bytes.insert(format!("bin/{long_subpath}command-name-{index}.js"), None);
    }
    assert_eq!(resolve_package_bins(&manifest, &over_bytes), None);
}

#[test]
fn bin_paths_clamp_parent_segments_without_relaxing_metadata_validation() {
    for raw in [
        "../dist/cli.js",
        "../../dist/cli.js",
        "lib/../../dist/cli.js",
        r"dist\cli.js",
        r"..\dist\cli.js",
    ] {
        assert_eq!(super::normalize_bin_path(raw).as_deref(), Some("dist/cli.js"));
        assert_eq!(normalize_package_relative_path(raw), None);
        for bin in [json!(raw), json!({ "tool": raw })] {
            let manifest = json!({ "name": "tool", "bin": bin });
            let files = BTreeMap::from([("dist/cli.js".to_string(), None)]);
            let bins = resolve_package_bins(&manifest, &files).expect("resolve internal target");
            assert_eq!(bins["tool"].path, "dist/cli.js");
            let tmp = tempdir().unwrap();
            let target = tmp.path().join("cli.js");
            std::fs::write(&target, b"console.log(1)").unwrap();
            let cas_paths = HashMap::from([("dist/cli.js".to_string(), target)]);
            let precalculated = super::resolve_package_bins_from_cas_paths(&manifest, &cas_paths)
                .expect("resolve CAS bin target");
            assert!(verify_package_bins(&precalculated, &manifest, &cas_paths));
            let mut escaped = precalculated;
            escaped.get_mut("tool").unwrap().path = raw.to_string();
            assert!(!verify_package_bins(&escaped, &manifest, &cas_paths));
        }
    }
}

#[test]
fn colon_bin_targets_fall_back_from_strict_precalculated_metadata() {
    let manifest = json!({ "name": "tool", "bin": { "tool": "../dist/cli:dev.js" } });
    assert_eq!(super::normalize_bin_path("../dist/cli:dev.js").as_deref(), Some("dist/cli:dev.js"));
    let files = BTreeMap::from([("dist/cli:dev.js".to_string(), None)]);
    assert_eq!(resolve_package_bins(&manifest, &files), None);
}
