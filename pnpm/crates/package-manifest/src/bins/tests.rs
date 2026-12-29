use std::collections::{
    BTreeMap,
    HashMap,
};

use serde_json::json;
use tempfile::tempdir;

use super::{
    EnvAssignment,
    MAX_PRECALCULATED_BINS,
    PackageBin,
    ScriptRuntime,
    normalize_package_relative_path,
    parse_shebang,
    parse_shebang_from_bytes,
    resolve_package_bins,
    resolve_package_bins_from_cas_paths,
    serialize_precalculated_bins,
    verify_package_bins,
};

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

fn runtime(env: &[(&str, &str)], prog: &str, args: &str) -> ScriptRuntime {
    ScriptRuntime {
        env: env
            .iter()
            .map(|(name, value)| EnvAssignment {
                name: (*name).to_string(),
                value: (*value).to_string(),
            })
            .collect(),
        prog: Some(prog.to_string()),
        args: args.to_string(),
    }
}

#[test]
fn shebang_env_assignments_precede_the_interpreter() {
    for (shebang, expected) in [
        (
            "#!/usr/bin/env -S A=1  B_2=--x=y:*,@z/?w=(1)&[2]{3}%~; C= node  --flag D=4",
            runtime(
                &[("A", "1"), ("B_2", "--x=y:*,@z/?w=(1)&[2]{3}%~;"), ("C", "")],
                "node",
                "  --flag D=4",
            ),
        ),
        ("#!/usr/bin/env -SA=1 node", runtime(&[("A", "1")], "node", "")),
        ("#!/usr/bin/env\tA=1\tnode", runtime(&[("A", "1")], "node", "")),
    ] {
        let parsed = parse_shebang(shebang).expect("shebang should parse");
        assert_eq!(parsed, expected, "{shebang}");
        assert!(parsed.is_shell_safe(), "{shebang}");
    }
}

#[test]
fn shebang_words_with_an_equals_sign_are_not_always_assignments() {
    for (shebang, expected) in [
        ("#!/bin/sh A=1 B=2", runtime(&[], "/bin/sh", " A=1 B=2")),
        ("#!A=1 node", runtime(&[], "A=1", " node")),
        ("#!/usr/bin/env -S --unset=A node", runtime(&[], "--unset=A", " node")),
        ("#!/usr/bin/env -S =1 node", runtime(&[], "=1", " node")),
        ("#!/usr/bin/env -S A=1 B='2 3' node", runtime(&[("A", "1")], "B='2", " 3' node")),
        ("#!/usr/bin/env -S A=$HOME node", runtime(&[], "A=$HOME", " node")),
    ] {
        assert_eq!(parse_shebang(shebang), Some(expected), "{shebang}");
    }
}

#[test]
fn shebang_that_only_assigns_variables_names_no_runtime() {
    assert_eq!(parse_shebang("#!/usr/bin/env -S A=1"), None);
    assert_eq!(parse_shebang("#!/usr/bin/env -S A=1 "), None);
}

#[test]
fn env_assignments_a_shim_does_not_quote_are_not_shell_safe() {
    for (name, value) in [
        ("", "1"),
        ("1A", "1"),
        ("A-B", "1"),
        ("A;B", "1"),
        ("A", "'1'"),
        ("A", "$B"),
        ("A", "`b`"),
        ("A", "!B!"),
        ("A", "^"),
        ("A", "#"),
        ("A", "\u{e9}"),
        ("A", "1\n2"),
    ] {
        assert!(
            !runtime(&[("SAFE", "1"), (name, value)], "node", "").is_shell_safe(),
            "{name}={value}"
        );
    }
}

/// The serialized form has no field for the variables, so linking has to read
/// the shebang from disk.
#[test]
fn a_shebang_that_sets_variables_has_no_precalculated_bins() {
    let shebang = b"#!/usr/bin/env -S A=1 node\n";
    let manifest = json!({ "name": "tool", "bin": { "plain": "plain.js", "tool": "cli.js" } });

    let archive_files = BTreeMap::from([
        ("cli.js".to_string(), parse_shebang_from_bytes(shebang)),
        ("plain.js".to_string(), None),
    ]);
    assert_eq!(resolve_package_bins(&manifest, &archive_files), None);

    let dir = tempdir().expect("tempdir");
    let files = HashMap::from([
        ("cli.js".to_string(), dir.path().join("cli.js")),
        ("plain.js".to_string(), dir.path().join("plain.js")),
    ]);
    std::fs::write(&files["cli.js"], shebang).expect("write cli");
    std::fs::write(&files["plain.js"], "").expect("write plain");
    assert_eq!(resolve_package_bins_from_cas_paths(&manifest, &files), None);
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
