#![allow(
    clippy::disallowed_methods,
    reason = "test setup starts processes the executor does not run"
)]
use super::{
    DlxArgs,
    DlxError,
    get_bin_name,
    scopeless,
};
use crate::cli_args::{
    add::{
        AllowBuildSelector,
        allow_build::AllowBuildError,
        parse_allow_build_selectors,
    },
    dlx::{
        cache::{
            apply_dlx_build_policy,
            create_cache_key,
            get_prepare_dir,
            get_valid_cache_dir,
            key::{
                CacheKeyInputs,
                CachePolicyInputs,
                MinimumReleaseAgeInput,
                TrustPolicyInput,
            },
            pnpmfile_hashes,
        },
        clean::clean_expired_dlx_cache,
    },
};
use clap::Parser;
#[cfg(windows)]
use command_extra::CommandExtra;
use indexmap::IndexMap;
use pnpm_config::{
    Config,
    PackageExtension,
    TrustPolicy,
};
use pnpm_fs::force_symlink_dir;
use pnpm_lockfile::{
    AgePolicyAction,
    RegistryOptions,
};
use pnpm_package_is_installable::{
    ArchitectureAxes,
    SupportedArchitectures,
};
use std::{
    collections::BTreeMap,
    fs,
    path::{
        Path,
        PathBuf,
    },
    time::{
        Duration,
        SystemTime,
    },
};
use tempfile::tempdir;

impl<'a> CacheKeyInputs<'a> {
    fn new(pkgs: &'a [String], registries: &'a BTreeMap<String, String>) -> Self {
        Self {
            pkgs,
            registries,
            allow_build: &[],
            supported_architectures: None,
            engine: None,
            release_tools: None,
            pnpmfiles: &[],
            policy: CachePolicyInputs::default(),
        }
    }
}

/// Parses `DlxArgs` as a flattened leaf so the architecture flags can be
/// exercised against the trailing `command` positional.
#[derive(Parser)]
#[command(version = "0.0.0", disable_version_flag = true)]
struct DlxArgsWrapper {
    #[command(flatten)]
    dlx: DlxArgs,
}

#[test]
fn architecture_flags_do_not_consume_the_trailing_command() {
    let parsed = DlxArgsWrapper::try_parse_from([
        "dlx",
        "--cpu",
        "arm64,x64",
        "--os",
        "linux",
        "--libc",
        "musl",
        "cowsay",
        "hello",
    ])
    .expect("parse dlx args");

    assert_eq!(parsed.dlx.cpu, ["arm64", "x64"], "comma-separated --cpu values are split");
    assert_eq!(parsed.dlx.os, ["linux"]);
    assert_eq!(parsed.dlx.libc, ["musl"]);
    assert_eq!(parsed.dlx.command, ["cowsay", "hello"], "the command must survive after the flags");
}

#[test]
fn architecture_flags_accumulate_and_default_empty() {
    let parsed = DlxArgsWrapper::try_parse_from(["dlx", "--cpu", "arm64", "--cpu", "x64", "tool"])
        .expect("parse dlx args");

    assert_eq!(parsed.dlx.cpu, ["arm64", "x64"]);
    assert!(parsed.dlx.os.is_empty());
    assert!(parsed.dlx.libc.is_empty());
    assert_eq!(parsed.dlx.command, ["tool"]);
}

#[test]
fn shell_mode_requires_package() {
    let error = DlxArgsWrapper::try_parse_from(["dlx", "-c", "echo hi"])
        .err()
        .expect("shell mode without --package must be rejected");
    assert_eq!(error.kind(), clap::error::ErrorKind::MissingRequiredArgument);
}

#[test]
fn shell_mode_with_package_accepts_the_script() {
    let parsed = DlxArgsWrapper::try_parse_from([
        "dlx",
        "--package",
        "cowsay",
        "--package",
        "lolcatjs",
        "-c",
        "echo hi | cowsay",
    ])
    .expect("parse shell mode with explicit packages");

    assert!(parsed.dlx.shell_mode);
    assert_eq!(parsed.dlx.package, ["cowsay", "lolcatjs"]);
    assert_eq!(parsed.dlx.command, ["echo hi | cowsay"], "the positional stays the shell script");
}

#[test]
fn flags_after_the_command_belong_to_the_command() {
    let parsed = DlxArgsWrapper::try_parse_from(["dlx", "node", "-e", "1", "--version"])
        .expect("parse dlx args");

    assert_eq!(parsed.dlx.command, ["node", "-e", "1", "--version"]);
}

#[test]
fn a_version_flag_before_the_command_prints_the_version() {
    for flag in ["--version", "-v"] {
        let error = DlxArgsWrapper::try_parse_from(["dlx", flag])
            .err()
            .unwrap_or_else(|| panic!("`dlx {flag}` must not parse {flag} as the command"));
        assert_eq!(error.kind(), clap::error::ErrorKind::DisplayVersion, "{flag}");
    }
}

#[test]
fn an_unknown_flag_before_the_command_is_rejected() {
    let error = DlxArgsWrapper::try_parse_from(["dlx", "--bogus"])
        .err()
        .expect("`dlx --bogus` must not parse --bogus as the command");
    assert_eq!(error.kind(), clap::error::ErrorKind::UnknownArgument);
}

fn regs(default: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    map.insert("default".to_string(), default.to_string());
    map
}

#[test]
fn create_cache_key_is_order_independent_and_deterministic() {
    let registries = regs("https://registry.npmjs.org/");
    let forward = ["a".to_string(), "b".to_string()];
    let reversed = ["b".to_string(), "a".to_string()];
    let key_forward = create_cache_key(&CacheKeyInputs::new(&forward, &registries));
    let key_reversed = create_cache_key(&CacheKeyInputs::new(&reversed, &registries));
    assert_eq!(key_forward, key_reversed, "the key must not depend on spec order");

    let versioned = ["a@1".to_string()];
    let key_versioned = create_cache_key(&CacheKeyInputs::new(&versioned, &registries));
    assert_ne!(key_forward, key_versioned, "different specs must produce different keys");
}

#[test]
fn create_cache_key_depends_on_registry() {
    let pkgs = ["cowsay".to_string()];
    let default_regs = regs("https://registry.npmjs.org/");
    let custom_regs = regs("https://example.test/");
    let key_default = create_cache_key(&CacheKeyInputs::new(&pkgs, &default_regs));
    let key_custom = create_cache_key(&CacheKeyInputs::new(&pkgs, &custom_regs));
    assert_ne!(key_default, key_custom, "a different registry must produce a different key");
}

#[test]
fn create_cache_key_depends_on_pnpmfiles() {
    let pkgs = ["cowsay".to_string()];
    let registries = regs("https://registry.npmjs.org/");
    let key_none = create_cache_key(&CacheKeyInputs::new(&pkgs, &registries));
    let key_hook = create_cache_key(&CacheKeyInputs {
        pnpmfiles: &["abc123".to_string()],
        ..CacheKeyInputs::new(&pkgs, &registries)
    });
    assert_ne!(key_none, key_hook, "a pnpmfile must change the cache key");
    let key_other_hook = create_cache_key(&CacheKeyInputs {
        pnpmfiles: &["def456".to_string()],
        ..CacheKeyInputs::new(&pkgs, &registries)
    });
    assert_ne!(key_hook, key_other_hook, "editing the pnpmfile must change the cache key");
    let key_same_hook = create_cache_key(&CacheKeyInputs {
        pnpmfiles: &["abc123".to_string()],
        ..CacheKeyInputs::new(&pkgs, &registries)
    });
    assert_eq!(key_hook, key_same_hook, "an unchanged pnpmfile must reuse the cache");
}

#[test]
fn pnpmfile_hashes_follow_pnpmfile_contents() {
    let dir = tempdir().expect("temp dir");
    let global = dir.path().join("global.cjs");
    let configured = dir.path().join("configured.cjs");
    fs::write(&global, "module.exports = {}").expect("write global pnpmfile");
    fs::write(&configured, "module.exports = { hooks: {} }").expect("write configured pnpmfile");
    let mut config = Config {
        global_pnpmfile: Some(global),
        pnpmfile: Some(vec![configured.clone(), dir.path().join("missing.cjs")]),
        ..Config::default()
    };
    let before = pnpmfile_hashes(&config).expect("hash pnpmfiles");
    assert_eq!(before.len(), 2, "a missing pnpmfile contributes no hash");
    assert_eq!(before, pnpmfile_hashes(&config).expect("hash pnpmfiles"));

    fs::write(&configured, "module.exports = { hooks: { readPackage: (pkg) => pkg } }")
        .expect("edit configured pnpmfile");
    let after = pnpmfile_hashes(&config).expect("hash pnpmfiles");
    assert_eq!(before[0], after[0], "the unchanged global pnpmfile keeps its hash");
    assert_ne!(before[1], after[1], "editing the configured pnpmfile changes its hash");

    fs::write(&configured, b"// \xff\nmodule.exports = {}").expect("write non-UTF-8 pnpmfile");
    let non_utf8 = pnpmfile_hashes(&config).expect("a non-UTF-8 pnpmfile still hashes");
    assert_ne!(after[1], non_utf8[1]);

    config.ignore_pnpmfile = true;
    assert!(pnpmfile_hashes(&config).expect("hash pnpmfiles").is_empty());
}

#[test]
fn pnpmfile_hashes_resolve_extensionless_pnpmfiles() {
    let dir = tempdir().expect("temp dir");
    let hook_js = dir.path().join("hook.js");
    let hook_cjs = dir.path().join("hook.cjs");
    fs::write(&hook_cjs, "module.exports = { hooks: {} }").expect("write hook.cjs");
    let config = Config { pnpmfile: Some(vec![dir.path().join("hook")]), ..Config::default() };
    let cjs_only = pnpmfile_hashes(&config).expect("hash pnpmfiles");
    assert_eq!(cjs_only.len(), 1, "an extensionless path with a .cjs sibling hashes");

    fs::write(&hook_js, "module.exports = { hooks: { readPackage: (pkg) => pkg } }")
        .expect("write hook.js");
    let both = pnpmfile_hashes(&config).expect("hash pnpmfiles");
    assert_ne!(cjs_only, both, "adding hook.js switches the hash to the file Node loads");

    fs::write(&hook_js, "module.exports = { hooks: {} }").expect("edit hook.js");
    let js_edited = pnpmfile_hashes(&config).expect("hash pnpmfiles");
    assert_ne!(both, js_edited, "editing the hook.js Node loads changes the hash");

    fs::write(&hook_cjs, "module.exports = { hooks: { readPackage: (pkg) => pkg } }")
        .expect("edit hook.cjs");
    let cjs_edited = pnpmfile_hashes(&config).expect("hash pnpmfiles");
    assert_eq!(js_edited, cjs_edited, "editing the unloaded .cjs sibling must not change the key");
}

#[test]
fn pnpmfile_hashes_resolve_dotted_pnpmfile_names() {
    let dir = tempdir().expect("temp dir");
    let hook_js = dir.path().join("my.hook.js");
    let hook_cjs = dir.path().join("my.hook.cjs");
    fs::write(&hook_cjs, "module.exports = { hooks: {} }").expect("write my.hook.cjs");
    fs::write(&hook_js, "module.exports = { hooks: { readPackage: (pkg) => pkg } }")
        .expect("write my.hook.js");
    let config = Config { pnpmfile: Some(vec![dir.path().join("my.hook")]), ..Config::default() };
    let before = pnpmfile_hashes(&config).expect("hash pnpmfiles");
    assert_eq!(before.len(), 1, "a dotted name with .js and .cjs siblings hashes");

    fs::write(&hook_js, "module.exports = { hooks: {} }").expect("edit my.hook.js");
    let js_edited = pnpmfile_hashes(&config).expect("hash pnpmfiles");
    assert_ne!(before, js_edited, "editing the my.hook.js Node loads changes the hash");

    fs::write(&hook_cjs, "module.exports = { hooks: { readPackage: (pkg) => pkg } }")
        .expect("edit my.hook.cjs");
    let cjs_edited = pnpmfile_hashes(&config).expect("hash pnpmfiles");
    assert_eq!(js_edited, cjs_edited, "editing the unloaded .cjs sibling must not change the key");
}

#[test]
fn pnpmfile_hashes_skip_directory_candidates() {
    let dir = tempdir().expect("temp dir");
    fs::create_dir(dir.path().join("hook.js")).expect("create hook.js directory");
    let hook_json = dir.path().join("hook.json");
    fs::write(&hook_json, r#"{"hooks":{}}"#).expect("write hook.json");
    fs::write(dir.path().join("hook.cjs"), "module.exports = { hooks: {} }")
        .expect("write hook.cjs");
    let config = Config { pnpmfile: Some(vec![dir.path().join("hook")]), ..Config::default() };
    let before = pnpmfile_hashes(&config).expect("hash pnpmfiles");
    assert_eq!(before.len(), 1, "a directory named hook.js must not stop the lookup");

    fs::write(&hook_json, r#"{"hooks":{"readPackage":null}}"#).expect("edit hook.json");
    let after = pnpmfile_hashes(&config).expect("hash pnpmfiles");
    assert_ne!(before, after, "editing the hook.json Node loads changes the hash");
}

#[test]
fn pnpmfile_hashes_error_on_directory_pnpmfile() {
    let dir = tempdir().expect("temp dir");
    let hook_cjs = dir.path().join("hook.cjs");
    fs::create_dir(&hook_cjs).expect("create hook.cjs directory");
    fs::write(hook_cjs.join("index.js"), "module.exports = { hooks: {} }")
        .expect("write hook.cjs/index.js");
    let config = Config { pnpmfile: Some(vec![hook_cjs]), ..Config::default() };
    assert!(
        pnpmfile_hashes(&config).is_err(),
        "a directory named hook.cjs must error, not drop the hook",
    );

    let hook = dir.path().join("hook");
    fs::create_dir(&hook).expect("create hook directory");
    let config = Config { pnpmfile: Some(vec![hook]), ..Config::default() };
    assert!(
        pnpmfile_hashes(&config).is_err(),
        "an extensionless directory with no sibling file must error",
    );
}

#[cfg(unix)]
#[test]
fn pnpmfile_hashes_error_on_special_file_pnpmfile() {
    let dir = tempdir().expect("temp dir");
    let hook_cjs = dir.path().join("hook.cjs");
    let _listener = std::os::unix::net::UnixListener::bind(&hook_cjs).expect("bind hook.cjs");
    let config = Config { pnpmfile: Some(vec![hook_cjs]), ..Config::default() };
    assert!(
        pnpmfile_hashes(&config).is_err(),
        "a socket named hook.cjs must error, not drop the hook",
    );
}

#[test]
fn pnpmfile_hashes_error_on_directory_with_cjs_sibling() {
    let dir = tempdir().expect("temp dir");
    let hook = dir.path().join("hook");
    fs::create_dir(&hook).expect("create hook directory");
    fs::write(hook.join("index.js"), "module.exports = { hooks: {} }")
        .expect("write hook/index.js");
    fs::write(dir.path().join("hook.cjs"), "module.exports = { hooks: {} }")
        .expect("write hook.cjs");
    let config = Config { pnpmfile: Some(vec![dir.path().join("hook")]), ..Config::default() };
    assert!(
        pnpmfile_hashes(&config).is_err(),
        "a .cjs sibling must not win over a directory Node loads via its index",
    );
}

#[test]
fn pnpmfile_hashes_prefer_sibling_file_over_directory() {
    let dir = tempdir().expect("temp dir");
    let hook = dir.path().join("hook");
    fs::create_dir(&hook).expect("create hook directory");
    fs::write(hook.join("index.js"), "module.exports = { hooks: {} }")
        .expect("write hook/index.js");
    let hook_js = dir.path().join("hook.js");
    fs::write(&hook_js, "module.exports = { hooks: { readPackage: (pkg) => pkg } }")
        .expect("write hook.js");
    let config = Config { pnpmfile: Some(vec![dir.path().join("hook")]), ..Config::default() };
    let before = pnpmfile_hashes(&config).expect("hash pnpmfiles");
    assert_eq!(before.len(), 1, "a hook.js sibling wins over a hook directory");

    fs::write(hook.join("index.js"), "module.exports = { hooks: { readPackage: (pkg) => pkg } }")
        .expect("edit hook/index.js");
    let index_edited = pnpmfile_hashes(&config).expect("hash pnpmfiles");
    assert_eq!(before, index_edited, "editing hook/index.js must not change the key");

    fs::write(&hook_js, "module.exports = { hooks: {} }").expect("edit hook.js");
    let js_edited = pnpmfile_hashes(&config).expect("hash pnpmfiles");
    assert_ne!(before, js_edited, "editing the hook.js Node loads changes the hash");
}

#[test]
fn create_cache_key_changes_with_allow_build_and_negation() {
    let pkgs = ["cowsay".to_string()];
    let registries = regs("https://registry.npmjs.org/");
    let key_none = create_cache_key(&CacheKeyInputs::new(&pkgs, &registries));
    let key_allowed = create_cache_key(&CacheKeyInputs {
        allow_build: &[AllowBuildSelector { name: "cowsay", allowed: true }],
        ..CacheKeyInputs::new(&pkgs, &registries)
    });
    let key_denied = create_cache_key(&CacheKeyInputs {
        allow_build: &[AllowBuildSelector { name: "cowsay", allowed: false }],
        ..CacheKeyInputs::new(&pkgs, &registries)
    });
    assert_ne!(key_none, key_allowed, "allow_build must change the key");
    assert_ne!(key_none, key_denied, "negated allow_build must change the key");
    assert_ne!(key_allowed, key_denied, "`pkg` and `!pkg` must produce different keys");

    let key_overridden_to_deny = create_cache_key(&CacheKeyInputs {
        allow_build: &[
            AllowBuildSelector { name: "cowsay", allowed: true },
            AllowBuildSelector { name: "cowsay", allowed: false },
        ],
        ..CacheKeyInputs::new(&pkgs, &registries)
    });
    assert_eq!(key_denied, key_overridden_to_deny, "last selector verdict wins per package");
}

#[test]
fn create_cache_key_allow_build_is_order_independent() {
    let pkgs = ["cowsay".to_string()];
    let registries = regs("https://registry.npmjs.org/");
    let key_forward = create_cache_key(&CacheKeyInputs {
        allow_build: &[
            AllowBuildSelector { name: "a", allowed: true },
            AllowBuildSelector { name: "b", allowed: false },
        ],
        ..CacheKeyInputs::new(&pkgs, &registries)
    });
    let key_reversed = create_cache_key(&CacheKeyInputs {
        allow_build: &[
            AllowBuildSelector { name: "b", allowed: false },
            AllowBuildSelector { name: "a", allowed: true },
        ],
        ..CacheKeyInputs::new(&pkgs, &registries)
    });
    assert_eq!(key_forward, key_reversed, "allow_build order must not affect the key");
}

#[test]
fn create_cache_key_changes_with_overrides_and_preserves_entry_order() {
    let pkgs = ["cowsay".to_string()];
    let registries = regs("https://registry.npmjs.org/");
    let base = create_cache_key(&CacheKeyInputs::new(&pkgs, &registries));

    let forward = IndexMap::from([
        ("alpha@^1.0.0".to_string(), "1.0.0".to_string()),
        ("alpha@>=1.0.0".to_string(), "1.2.0".to_string()),
    ]);
    let reversed = IndexMap::from([
        ("alpha@>=1.0.0".to_string(), "1.2.0".to_string()),
        ("alpha@^1.0.0".to_string(), "1.0.0".to_string()),
    ]);
    let changed = IndexMap::from([
        ("alpha@^1.0.0".to_string(), "1.0.1".to_string()),
        ("alpha@>=1.0.0".to_string(), "1.2.0".to_string()),
    ]);
    let key_with = |overrides| {
        create_cache_key(&CacheKeyInputs {
            policy: CachePolicyInputs {
                overrides: Some(overrides),
                ..CachePolicyInputs::default()
            },
            ..CacheKeyInputs::new(&pkgs, &registries)
        })
    };
    assert_ne!(base, key_with(&forward), "overrides must change the cache key");
    assert_ne!(
        key_with(&forward),
        key_with(&reversed),
        "override entry order breaks ties on intersecting selectors and must change the key",
    );
    assert_ne!(key_with(&forward), key_with(&changed), "different override versions must differ");
}

#[test]
fn create_cache_key_changes_with_package_extensions() {
    let pkgs = ["cowsay".to_string()];
    let registries = regs("https://registry.npmjs.org/");
    let base = create_cache_key(&CacheKeyInputs::new(&pkgs, &registries));
    let key_with = |extensions| {
        create_cache_key(&CacheKeyInputs {
            policy: CachePolicyInputs {
                package_extensions: Some(extensions),
                ..CachePolicyInputs::default()
            },
            ..CacheKeyInputs::new(&pkgs, &registries)
        })
    };

    let empty = IndexMap::new();
    assert_eq!(base, key_with(&empty), "empty packageExtensions must leave the key unchanged");

    let broad_ext = PackageExtension {
        dependencies: Some(BTreeMap::from([("dep-a".to_string(), "^1.0.0".to_string())])),
        ..PackageExtension::default()
    };
    let narrow_ext = PackageExtension {
        dependencies: Some(BTreeMap::from([("dep-a".to_string(), "^2.0.0".to_string())])),
        ..PackageExtension::default()
    };
    let forward = IndexMap::from([
        ("alpha".to_string(), broad_ext.clone()),
        ("alpha@^1.0.0".to_string(), narrow_ext.clone()),
    ]);
    let reversed = IndexMap::from([
        ("alpha@^1.0.0".to_string(), narrow_ext),
        ("alpha".to_string(), broad_ext),
    ]);
    let different = IndexMap::from([(
        "alpha".to_string(),
        PackageExtension {
            dependencies: Some(BTreeMap::from([("dep-a".to_string(), "^3.0.0".to_string())])),
            ..PackageExtension::default()
        },
    )]);
    assert_ne!(base, key_with(&forward), "packageExtensions must change the cache key");
    assert_ne!(
        key_with(&forward),
        key_with(&reversed),
        "extension selector order decides precedence on overlapping selectors and must change the key",
    );
    assert_ne!(key_with(&forward), key_with(&different), "different extensions must differ");
}

/// A cached install of a `gh-release:` tool holds the asset and the command
/// one workspace's `ghReleaseTools` named. An entry of a repository no
/// requested tool is from decides nothing about the install.
#[test]
fn create_cache_key_changes_with_the_release_tool_entries_of_the_requested_tools() {
    let registries = regs("https://registry.npmjs.org/");
    let key_of = |pkg: &str, tools: serde_json::Value| {
        let pkgs = [pkg.to_string()];
        let tools = serde_json::from_value(tools).expect("ghReleaseTools");
        create_cache_key(&CacheKeyInputs {
            release_tools: Some(&tools),
            ..CacheKeyInputs::new(&pkgs, &registries)
        })
    };
    let named = serde_json::json!({"acme/kit": {"asset": "kit-{{.OS}}"}});
    let renamed = serde_json::json!({"acme/kit": {"asset": "kit-{{.OS}}-static"}});
    let with_other = serde_json::json!({
        "acme/kit": {"asset": "kit-{{.OS}}"},
        "acme/other": {"asset": "other-{{.OS}}"},
    });
    for tool in ["gh-release:acme/kit", "kit-cli@gh-release:acme/kit@^2"] {
        let base = key_of(tool, serde_json::json!({}));
        assert_ne!(base, key_of(tool, named.clone()), "{tool}");
        assert_ne!(key_of(tool, named.clone()), key_of(tool, renamed.clone()), "{tool}");
        assert_eq!(key_of(tool, named.clone()), key_of(tool, with_other.clone()), "{tool}");
    }
    let unrelated = key_of("cowsay", serde_json::json!({}));
    assert_eq!(unrelated, key_of("cowsay", with_other));
}

/// An override can point the requested tool at another repository, whose
/// entry then decides the install.
#[test]
fn create_cache_key_holds_every_release_tool_entry_under_overrides() {
    let pkgs = ["kit@gh-release:acme/original@^2".to_string()];
    let registries = regs("https://registry.npmjs.org/");
    let overrides = IndexMap::from([("kit".to_string(), "gh-release:acme/fork@^2".to_string())]);
    let key_of = |fork_asset: &str| {
        let tools = serde_json::json!({"acme/fork": {"asset": fork_asset}});
        let tools = serde_json::from_value(tools).expect("ghReleaseTools");
        create_cache_key(&CacheKeyInputs {
            release_tools: Some(&tools),
            policy: CachePolicyInputs {
                overrides: Some(&overrides),
                ..CachePolicyInputs::default()
            },
            ..CacheKeyInputs::new(&pkgs, &registries)
        })
    };
    assert_ne!(key_of("kit-{{.OS}}"), key_of("kit-{{.OS}}-static"));
}

#[test]
fn create_cache_key_changes_with_release_age_and_trust_policies() {
    let pkgs = ["cowsay".to_string()];
    let registries = regs("https://registry.npmjs.org/");
    let base = create_cache_key(&CacheKeyInputs::new(&pkgs, &registries));
    let key_for = |policy| {
        create_cache_key(&CacheKeyInputs { policy, ..CacheKeyInputs::new(&pkgs, &registries) })
    };

    let age_strict = key_for(CachePolicyInputs {
        minimum_release_age: Some(MinimumReleaseAgeInput {
            minutes: 1440,
            exclude: &[],
            strict: true,
            ignore_missing_time: false,
        }),
        ..CachePolicyInputs::default()
    });
    let age_non_strict = key_for(CachePolicyInputs {
        minimum_release_age: Some(MinimumReleaseAgeInput {
            minutes: 1440,
            exclude: &[],
            strict: false,
            ignore_missing_time: false,
        }),
        ..CachePolicyInputs::default()
    });
    let excludes_first = ["a".to_string(), "b".to_string()];
    let excludes_reversed = ["b".to_string(), "a".to_string()];
    let age_excluded_first = key_for(CachePolicyInputs {
        minimum_release_age: Some(MinimumReleaseAgeInput {
            minutes: 1440,
            exclude: &excludes_first,
            strict: true,
            ignore_missing_time: false,
        }),
        ..CachePolicyInputs::default()
    });
    let age_excluded_reversed = key_for(CachePolicyInputs {
        minimum_release_age: Some(MinimumReleaseAgeInput {
            minutes: 1440,
            exclude: &excludes_reversed,
            strict: true,
            ignore_missing_time: false,
        }),
        ..CachePolicyInputs::default()
    });
    assert_ne!(base, age_strict);
    assert_ne!(age_strict, age_non_strict);
    assert_ne!(age_strict, age_excluded_first);
    assert_eq!(age_excluded_first, age_excluded_reversed);

    let trust = key_for(CachePolicyInputs {
        trust_policy: Some(TrustPolicyInput {
            exclude: &[],
            ignore_after: None,
            ignore_missing_time: false,
        }),
        ..CachePolicyInputs::default()
    });
    let trust_ignore_after = key_for(CachePolicyInputs {
        trust_policy: Some(TrustPolicyInput {
            exclude: &[],
            ignore_after: Some(60),
            ignore_missing_time: false,
        }),
        ..CachePolicyInputs::default()
    });
    let trust_lockfile =
        key_for(CachePolicyInputs { trust_lockfile: true, ..CachePolicyInputs::default() });
    let allow_exotic =
        key_for(CachePolicyInputs { block_exotic_subdeps: false, ..CachePolicyInputs::default() });
    assert_ne!(base, trust);
    assert_ne!(trust, trust_ignore_after);
    assert_ne!(base, trust_lockfile);
    assert_ne!(base, allow_exotic);
}

#[test]
fn create_cache_key_changes_with_reference_time() {
    let pkgs = ["cowsay".to_string()];
    let registries = regs("https://registry.npmjs.org/");
    let key_for = |config: &Config| {
        create_cache_key(&CacheKeyInputs {
            policy: CachePolicyInputs::from_config(config),
            ..CacheKeyInputs::new(&pkgs, &registries)
        })
    };
    let pinned = |time: &str| Some(time.parse().expect("valid RFC 3339 time"));
    let aged = Config { minimum_release_age: Some(1440), ..Config::default() };
    let aged_at = |time| Config { reference_time: pinned(time), ..aged.clone() };

    assert_ne!(
        key_for(&aged),
        key_for(&aged_at("2026-01-01T00:00:00Z")),
        "a pin the age cutoff counts back from must change the key",
    );
    assert_ne!(
        key_for(&aged_at("2026-01-01T00:00:00Z")),
        key_for(&aged_at("2026-02-01T00:00:00Z")),
        "two pins must give two keys",
    );
    let unaged = Config { minimum_release_age: None, ..Config::default() };
    let unused_pin = Config { reference_time: pinned("2026-01-01T00:00:00Z"), ..unaged.clone() };
    assert_eq!(
        key_for(&unaged),
        key_for(&unused_pin),
        "a pin no age or trust window counts back from must leave the key unchanged",
    );
}

#[test]
fn create_cache_key_changes_with_the_global_missing_time_under_a_trust_policy() {
    let pkgs = ["cowsay".to_string()];
    let registries = regs("https://registry.npmjs.org/");
    let key_for = |ignore_missing_time| {
        let config = Config {
            minimum_release_age: None,
            minimum_release_age_ignore_missing_time: ignore_missing_time,
            trust_policy: TrustPolicy::NoDowngrade,
            ..Config::default()
        };
        create_cache_key(&CacheKeyInputs {
            policy: CachePolicyInputs::from_config(&config),
            ..CacheKeyInputs::new(&pkgs, &registries)
        })
    };
    assert_ne!(key_for(true), key_for(false));
}

#[test]
fn create_cache_key_changes_with_a_registry_missing_time() {
    let pkgs = ["cowsay".to_string()];
    let registries = regs("https://registry.npmjs.org/");
    let key_for = |config: &Config, missing_time| {
        let config = Config {
            registry_options_by_url: BTreeMap::from([(
                "https://registry.npmjs.org/".to_string(),
                RegistryOptions { missing_time, ..RegistryOptions::default() },
            )]),
            ..config.clone()
        };
        create_cache_key(&CacheKeyInputs {
            policy: CachePolicyInputs::from_config(&config),
            ..CacheKeyInputs::new(&pkgs, &registries)
        })
    };
    let unchecked = Config { minimum_release_age: None, ..Config::default() };
    let aged = Config { minimum_release_age: Some(1440), ..Config::default() };
    let trusted = Config { trust_policy: TrustPolicy::NoDowngrade, ..unchecked.clone() };

    for config in [&aged, &trusted] {
        let warn = key_for(config, Some(AgePolicyAction::Warn));
        let error = key_for(config, Some(AgePolicyAction::Error));
        let unset = key_for(config, None);
        assert_ne!(warn, error);
        assert_ne!(unset, warn);
        assert_ne!(unset, error);
    }
    assert_eq!(
        key_for(&unchecked, None),
        key_for(&unchecked, Some(AgePolicyAction::Error)),
        "a missingTime no policy reads must leave the key unchanged",
    );
}

#[test]
fn apply_dlx_build_policy_honors_negated_and_missing_selectors() {
    for invalid in [[String::new()], ["!".to_string()]] {
        assert!(
            matches!(parse_allow_build_selectors(&invalid), Err(AllowBuildError::MissingPackage)),
            "empty selector {invalid:?} must fail with AllowBuildError::MissingPackage",
        );
    }

    let raw = ["!demo-pkg".to_string(), "extra-dep".to_string(), "!denied-dep".to_string()];
    let parsed = parse_allow_build_selectors(&raw).expect("parse selectors");
    let mut config = Config { dangerously_allow_all_builds: true, ..Config::default() };
    config.allow_builds.insert("caller-pkg".to_string(), true);

    apply_dlx_build_policy(&mut config, &["demo-pkg@1.0.0".to_string()], &parsed);

    assert!(!config.dangerously_allow_all_builds);
    assert_eq!(config.allow_builds.get("caller-pkg"), None, "caller allowBuilds must not leak");
    assert_eq!(
        config.allow_builds.get("demo-pkg"),
        Some(&false),
        "`!demo-pkg` must override the default true for the executed package",
    );
    assert_eq!(config.allow_builds.get("extra-dep"), Some(&true));
    assert_eq!(config.allow_builds.get("denied-dep"), Some(&false));
}

#[test]
fn create_cache_key_changes_with_supported_architectures() {
    let pkgs = ["cowsay".to_string()];
    let registries = regs("https://registry.npmjs.org/");
    let base = create_cache_key(&CacheKeyInputs::new(&pkgs, &registries));

    let arm = SupportedArchitectures::Axes(ArchitectureAxes {
        cpu: Some(vec!["arm64".to_string()]),
        ..Default::default()
    });
    let x64 = SupportedArchitectures::Axes(ArchitectureAxes {
        cpu: Some(vec!["x64".to_string()]),
        ..Default::default()
    });
    let key_arm = create_cache_key(&CacheKeyInputs {
        supported_architectures: Some(&arm),
        ..CacheKeyInputs::new(&pkgs, &registries)
    });
    let key_x64 = create_cache_key(&CacheKeyInputs {
        supported_architectures: Some(&x64),
        ..CacheKeyInputs::new(&pkgs, &registries)
    });

    assert_ne!(base, key_arm, "an architecture override must change the key");
    assert_ne!(key_arm, key_x64, "different --cpu values must produce different keys");

    let arm_dup = SupportedArchitectures::Axes(ArchitectureAxes {
        cpu: Some(vec!["arm64".to_string(), "arm64".to_string()]),
        ..Default::default()
    });
    assert_eq!(
        key_arm,
        create_cache_key(&CacheKeyInputs {
            supported_architectures: Some(&arm_dup),
            ..CacheKeyInputs::new(&pkgs, &registries)
        }),
        "duplicate cpu values must not change the key",
    );
}

#[test]
fn create_cache_key_changes_with_the_platforms_it_names() {
    let pkgs = ["cowsay".to_string()];
    let registries = regs("https://registry.npmjs.org/");
    let base = create_cache_key(&CacheKeyInputs::new(&pkgs, &registries));
    let listed = |platforms: &[&str]| {
        SupportedArchitectures::Platforms(
            platforms
                .iter()
                .map(|platform| platform.parse())
                .map(Result::unwrap)
                .collect(),
        )
    };
    let key = |supported| {
        create_cache_key(&CacheKeyInputs {
            supported_architectures: Some(supported),
            ..CacheKeyInputs::new(&pkgs, &registries)
        })
    };

    let linux = listed(&["linux-x64"]);
    let darwin = listed(&["darwin-arm64"]);
    assert_ne!(base, key(&linux), "naming a platform must change the key");
    assert_ne!(key(&linux), key(&darwin), "different platforms must produce different keys");

    let spelled_twice = listed(&["x86_64-unknown-linux-gnu", "linux-x64"]);
    assert_eq!(
        key(&linux),
        key(&spelled_twice),
        "two spellings of one platform must not change the key",
    );
    let written = listed(&["linux-x64", "darwin-arm64"]);
    let reversed = listed(&["darwin-arm64", "linux-x64"]);
    assert_ne!(
        key(&written),
        key(&reversed),
        "the first platform decides the runtime archive, so the order must change the key",
    );

    let here = listed(&["current"]);
    let elsewhere = listed(&["linux-arm64-musl"]);
    assert_ne!(base, key(&here), "the platform the install runs on must change the key");
    assert_ne!(
        key(&here),
        key(&elsewhere),
        "current must be recorded as the platform it resolves to, not as the word",
    );

    let axes = SupportedArchitectures::Axes(ArchitectureAxes {
        os: Some(vec!["linux".to_string()]),
        cpu: Some(vec!["x64".to_string()]),
        ..Default::default()
    });
    assert_ne!(
        key(&linux),
        key(&axes),
        "naming a platform and crossing the axes into it are different installs",
    );
}

#[test]
fn get_prepare_dir_encodes_time_and_pid_in_base36() {
    let base = std::path::Path::new("/cache/dlx/key");
    // 6699 = 5*36^2 + 6*36 + 3 -> "563"; 255 = 7*36 + 3 -> "73".
    let now = SystemTime::UNIX_EPOCH + Duration::from_millis(6699);
    let dir = get_prepare_dir(base, now, 255);
    assert_eq!(dir, base.join("563-73"));
}

#[test]
fn scopeless_strips_scope() {
    assert_eq!(scopeless("cowsay"), "cowsay");
    assert_eq!(scopeless("@scope/pkg"), "pkg");
    assert_eq!(scopeless("@scope"), "@scope");
}

#[test]
fn get_valid_cache_dir_is_none_for_missing_or_plain_dir() {
    let dir = tempdir().expect("temp dir");
    let missing = dir.path().join("pkg");
    assert!(get_valid_cache_dir(&missing, 1440, SystemTime::now()).is_none());

    let plain = dir.path().join("plain");
    fs::create_dir(&plain).expect("create plain dir");
    assert!(
        get_valid_cache_dir(&plain, 1440, SystemTime::now()).is_none(),
        "a non-symlink must not be treated as a valid cache",
    );
}

#[cfg(unix)]
#[test]
fn get_valid_cache_dir_honors_max_age() {
    let dir = tempdir().expect("temp dir");
    let target = dir.path().join("prepared");
    fs::create_dir(&target).expect("create target");
    let link = dir.path().join("pkg");
    std::os::unix::fs::symlink(&target, &link).expect("symlink");

    let mtime = fs::symlink_metadata(&link)
        .expect("lstat")
        .modified()
        .expect("mtime");

    let within = mtime + Duration::from_secs(1440 * 60 - 1);
    assert_eq!(
        get_valid_cache_dir(&link, 1440, within).as_deref(),
        Some(fs::canonicalize(&target).expect("canonicalize").as_path()),
    );

    let past = mtime + Duration::from_mins(1441);
    assert!(get_valid_cache_dir(&link, 1440, past).is_none(), "an expired link must be rejected");
}

fn cache_entry(cache_dir: &Path, key: &str, prepare: &str) -> PathBuf {
    let prepare_dir = prepare_dir(cache_dir, key, prepare);
    force_symlink_dir(&prepare_dir, &entry_dir(cache_dir, key).join("pkg"))
        .expect("point pkg at the prepare dir");
    prepare_dir
}

fn prepare_dir(cache_dir: &Path, key: &str, prepare: &str) -> PathBuf {
    let prepare_dir = entry_dir(cache_dir, key).join(prepare);
    fs::create_dir_all(&prepare_dir).expect("create the prepare dir");
    prepare_dir
}

fn entry_dir(cache_dir: &Path, key: &str) -> PathBuf {
    cache_dir.join("dlx").join(key)
}

fn link_mtime(cache_dir: &Path, key: &str) -> SystemTime {
    fs::symlink_metadata(entry_dir(cache_dir, key).join("pkg"))
        .expect("lstat the pkg link")
        .modified()
        .expect("pkg link mtime")
}

fn entry_mtime(cache_dir: &Path, key: &str) -> SystemTime {
    fs::symlink_metadata(entry_dir(cache_dir, key))
        .expect("lstat the entry")
        .modified()
        .expect("entry mtime")
}

#[test]
fn clean_expired_dlx_cache_reclaims_an_entry_that_outlived_max_age() {
    let dir = tempdir().expect("temp dir");
    cache_entry(dir.path(), "key", "1-1");

    let now = link_mtime(dir.path(), "key") + Duration::from_mins(8);
    clean_expired_dlx_cache(dir.path(), 7, now).expect("clean the dlx cache");

    assert!(!dir.path().join("dlx/key").exists(), "the expired entry must be removed");
}

#[test]
fn clean_expired_dlx_cache_keeps_an_entry_inside_max_age() {
    let dir = tempdir().expect("temp dir");
    cache_entry(dir.path(), "key", "1-1");

    let now = link_mtime(dir.path(), "key");
    clean_expired_dlx_cache(dir.path(), 7, now).expect("clean the dlx cache");

    assert!(dir.path().join("dlx/key").exists(), "an entry inside max age must survive");
    assert!(dir.path().join("dlx/key/1-1").exists(), "the prepare dir it points at must survive");
}

#[test]
fn clean_expired_dlx_cache_keeps_an_entry_exactly_at_max_age() {
    let dir = tempdir().expect("temp dir");
    cache_entry(dir.path(), "key", "1-1");

    let now = link_mtime(dir.path(), "key") + Duration::from_mins(7);
    clean_expired_dlx_cache(dir.path(), 7, now).expect("clean the dlx cache");

    assert!(
        dir.path().join("dlx/key").exists(),
        "an entry exactly at dlxCacheMaxAge is still fresh",
    );
}

#[test]
fn clean_expired_dlx_cache_removes_every_entry_at_max_age_zero() {
    let dir = tempdir().expect("temp dir");
    cache_entry(dir.path(), "first", "1-1");
    cache_entry(dir.path(), "second", "2-2");
    let stray_file = dir.path().join("dlx/stray-file");
    fs::write(&stray_file, "noise").expect("write a file among the entries");

    let now = link_mtime(dir.path(), "first").max(link_mtime(dir.path(), "second"));
    clean_expired_dlx_cache(dir.path(), 0, now).expect("clean the dlx cache");

    assert!(!dir.path().join("dlx/first").exists(), "a zero max age expires every entry");
    assert!(!dir.path().join("dlx/second").exists(), "a zero max age expires every entry");
    assert!(stray_file.exists(), "a file directly under dlx is not a cache entry");
}

#[test]
fn clean_expired_dlx_cache_is_a_no_op_without_a_dlx_dir() {
    let dir = tempdir().expect("temp dir");

    clean_expired_dlx_cache(dir.path(), 7, SystemTime::now())
        .expect("a missing dlx dir is not an error");
}

#[test]
fn clean_expired_dlx_cache_errors_when_dlx_is_not_a_directory() {
    let dir = tempdir().expect("temp dir");
    fs::write(dir.path().join("dlx"), "not a directory").expect("write a dlx file");

    assert!(
        clean_expired_dlx_cache(dir.path(), 7, SystemTime::now()).is_err(),
        "a dlx path that cannot be enumerated must surface the error",
    );
}

#[test]
fn clean_expired_dlx_cache_does_not_follow_a_linked_dlx_root() {
    let dir = tempdir().expect("temp dir");
    let outside = tempdir().expect("outside temp dir");
    let outside_entry = outside.path().join("key").join("1-1");
    fs::create_dir_all(&outside_entry).expect("create the outside entry");
    force_symlink_dir(outside.path(), &dir.path().join("dlx")).expect("link dlx outside the cache");

    clean_expired_dlx_cache(dir.path(), 0, SystemTime::now()).expect("clean the dlx cache");

    assert!(outside_entry.exists(), "a linked dlx root must not lead the sweep outside the cache");
}

#[test]
fn clean_expired_dlx_cache_keeps_a_prepare_dir_that_has_no_link_yet() {
    let dir = tempdir().expect("temp dir");
    let prepare = prepare_dir(dir.path(), "key", "1-1");

    clean_expired_dlx_cache(dir.path(), 7, SystemTime::now()).expect("clean the dlx cache");

    assert!(prepare.exists(), "a prepare dir a concurrent run is still filling must survive");
}

#[test]
fn clean_expired_dlx_cache_reclaims_a_linkless_entry_once_it_outlives_max_age() {
    let dir = tempdir().expect("temp dir");
    let prepare = prepare_dir(dir.path(), "key", "1-1");

    let now = entry_mtime(dir.path(), "key") + Duration::from_mins(8);
    clean_expired_dlx_cache(dir.path(), 7, now).expect("clean the dlx cache");

    assert!(!prepare.exists(), "a linkless entry that outlived max age must go");
}

#[test]
fn clean_expired_dlx_cache_keeps_a_replacement_prepare_dir_while_the_link_is_stale() {
    let dir = tempdir().expect("temp dir");
    let stale = cache_entry(dir.path(), "key", "1-1");
    // The replacement appears after the link was last repointed, so the link
    // is expired while the entry itself is not.
    std::thread::sleep(Duration::from_secs(1));
    let replacement = prepare_dir(dir.path(), "key", "2-2");

    let now = link_mtime(dir.path(), "key") + Duration::from_mins(7) + Duration::from_millis(500);
    clean_expired_dlx_cache(dir.path(), 7, now).expect("clean the dlx cache");

    assert!(dir.path().join("dlx/key").exists(), "the entry must survive while a run replaces it");
    assert!(stale.exists(), "the target pkg still points at must survive");
    assert!(replacement.exists(), "the replacement prepare dir must survive");
}

#[test]
fn clean_expired_dlx_cache_reclaims_a_superseded_prepare_dir_once_it_outlives_max_age() {
    let dir = tempdir().expect("temp dir");
    let superseded = prepare_dir(dir.path(), "key", "1-1");
    std::thread::sleep(Duration::from_secs(1));
    let current = cache_entry(dir.path(), "key", "2-2");

    let now = link_mtime(dir.path(), "key") + Duration::from_mins(7);
    clean_expired_dlx_cache(dir.path(), 7, now).expect("clean the dlx cache");

    assert!(current.exists(), "the prepare dir pkg points at must survive");
    assert!(!superseded.exists(), "a superseded prepare dir that outlived max age must go");
}

#[test]
fn clean_expired_dlx_cache_reclaims_an_entry_whose_pkg_is_not_a_symlink() {
    let dir = tempdir().expect("temp dir");
    let prepare = prepare_dir(dir.path(), "key", "1-1");
    fs::write(entry_dir(dir.path(), "key").join("pkg"), "not a link").expect("write a pkg file");

    let now = entry_mtime(dir.path(), "key") + Duration::from_mins(8);
    clean_expired_dlx_cache(dir.path(), 7, now).expect("clean the dlx cache");

    assert!(!prepare.exists(), "an entry whose pkg is not a symlink must be reclaimed");
}

#[test]
fn clean_expired_dlx_cache_keeps_fresh_orphans_under_a_broken_link() {
    let dir = tempdir().expect("temp dir");
    let gone = cache_entry(dir.path(), "key", "1-1");
    fs::remove_dir_all(&gone).expect("remove the link target");
    let orphan = prepare_dir(dir.path(), "key", "2-2");

    clean_expired_dlx_cache(dir.path(), 7, SystemTime::now()).expect("clean the dlx cache");

    assert!(
        fs::symlink_metadata(entry_dir(dir.path(), "key").join("pkg")).is_ok(),
        "the broken link must survive",
    );
    assert!(orphan.exists(), "a fresh prepare dir must survive a broken link");
}

#[cfg(unix)]
fn with_mode<Output>(dir: &Path, mode: u32, body: impl FnOnce() -> Output) -> Output {
    use std::os::unix::fs::PermissionsExt;
    let original = fs::metadata(dir).expect("stat the directory").permissions();
    fs::set_permissions(dir, fs::Permissions::from_mode(mode)).expect("set the directory mode");
    let result = body();
    fs::set_permissions(dir, original).expect("restore the directory mode");
    result
}

#[cfg(unix)]
#[test]
fn clean_expired_dlx_cache_surfaces_a_removal_failure() {
    let dir = tempdir().expect("temp dir");
    cache_entry(dir.path(), "key", "1-1");
    let now = link_mtime(dir.path(), "key") + Duration::from_mins(8);

    let result = with_mode(&entry_dir(dir.path(), "key"), 0o555, || {
        clean_expired_dlx_cache(dir.path(), 7, now)
    });

    assert!(result.is_err(), "a directory that cannot be removed must surface the error");
}

#[cfg(unix)]
#[test]
fn clean_expired_dlx_cache_surfaces_a_pkg_stat_failure() {
    let dir = tempdir().expect("temp dir");
    cache_entry(dir.path(), "key", "1-1");

    let result = with_mode(&entry_dir(dir.path(), "key"), 0o000, || {
        clean_expired_dlx_cache(dir.path(), 7, SystemTime::now())
    });

    assert!(result.is_err(), "an unreadable pkg link must surface the error");
}

#[cfg(unix)]
#[test]
fn clean_expired_dlx_cache_surfaces_an_unsearchable_dlx_dir() {
    let dir = tempdir().expect("temp dir");
    cache_entry(dir.path(), "key", "1-1");

    let result = with_mode(&dir.path().join("dlx"), 0o444, || {
        clean_expired_dlx_cache(dir.path(), 7, SystemTime::now())
    });

    assert!(result.is_err(), "an unsearchable dlx dir must surface the error");
}

#[cfg(unix)]
#[test]
fn clean_expired_dlx_cache_surfaces_an_orphan_removal_failure() {
    let dir = tempdir().expect("temp dir");
    let orphan = prepare_dir(dir.path(), "key", "1-1");
    std::thread::sleep(Duration::from_secs(1));
    cache_entry(dir.path(), "key", "2-2");
    let now = link_mtime(dir.path(), "key") + Duration::from_mins(7);

    let result = with_mode(&entry_dir(dir.path(), "key"), 0o555, || {
        clean_expired_dlx_cache(dir.path(), 7, now)
    });

    assert!(result.is_err(), "an orphan that cannot be removed must surface the error");
    assert!(orphan.exists(), "the orphan must survive when its removal fails");
}

#[test]
fn get_valid_cache_dir_treats_a_link_from_the_future_as_fresh() {
    let dir = tempdir().expect("temp dir");
    let prepare = prepare_dir(dir.path(), "key", "1-1");
    let link = entry_dir(dir.path(), "key").join("pkg");
    force_symlink_dir(&prepare, &link).expect("point pkg at the prepare dir");

    let before = link_mtime(dir.path(), "key") - Duration::from_secs(1);
    assert!(
        get_valid_cache_dir(&link, 7, before).is_some(),
        "a clock that reads before the link's mtime must not expire it",
    );
}

#[expect(
    clippy::needless_pass_by_value,
    reason = "test helper called from multiple sites with owned literals; by-value keeps the call sites clean"
)]
fn write_pkg(dir: &std::path::Path, name: &str, manifest: serde_json::Value) {
    let pkg_dir = dir.join("node_modules").join(name);
    fs::create_dir_all(&pkg_dir).expect("create pkg dir");
    fs::write(pkg_dir.join("package.json"), manifest.to_string()).expect("write pkg manifest");
}

fn cached_dir_with(dep: &str, manifest: serde_json::Value) -> tempfile::TempDir {
    let dir = tempdir().expect("temp dir");
    fs::write(
        dir.path().join("package.json"),
        serde_json::json!({ "dependencies": { dep: "1.0.0" } }).to_string(),
    )
    .expect("write root manifest");
    write_pkg(dir.path(), dep, manifest);
    dir
}

#[expect(
    clippy::needless_pass_by_value,
    reason = "test helper called from multiple sites with owned literals; by-value keeps the call sites clean"
)]
fn write_pkg_manifest(
    dir: &std::path::Path,
    name: &str,
    basename: &str,
    manifest: serde_json::Value,
) {
    let pkg_dir = dir.join("node_modules").join(name);
    fs::create_dir_all(&pkg_dir).expect("create pkg dir");
    fs::write(pkg_dir.join(basename), manifest.to_string()).expect("write pkg manifest");
}

fn cached_dir_with_manifest(
    dep: &str,
    basename: &str,
    manifest: serde_json::Value,
) -> tempfile::TempDir {
    let dir = tempdir().expect("temp dir");
    fs::write(
        dir.path().join("package.json"),
        serde_json::json!({ "dependencies": { dep: "1.0.0" } }).to_string(),
    )
    .expect("write root manifest");
    write_pkg_manifest(dir.path(), dep, basename, manifest);
    dir
}

#[test]
fn get_bin_name_returns_single_bin() {
    let dir = cached_dir_with(
        "cowsay",
        serde_json::json!({ "name": "cowsay", "version": "1.0.0", "bin": { "cowsay": "cli.js" } }),
    );
    assert_eq!(get_bin_name(dir.path()).expect("bin name"), "cowsay");
}

#[test]
fn get_bin_name_picks_the_scopeless_match_among_many() {
    let dir = cached_dir_with(
        "@scope/tool",
        serde_json::json!({
            "name": "@scope/tool",
            "version": "1.0.0",
            "bin": { "tool": "tool.js", "other": "other.js" },
        }),
    );
    assert_eq!(get_bin_name(dir.path()).expect("bin name"), "tool");
}

#[test]
fn get_bin_name_uses_installed_manifest_name_not_alias() {
    let dir = cached_dir_with(
        "alias",
        serde_json::json!({
            "name": "@scope/realtool",
            "version": "1.0.0",
            "bin": { "realtool": "r.js", "other": "o.js" },
        }),
    );
    assert_eq!(get_bin_name(dir.path()).expect("bin name"), "realtool");
}

#[test]
fn get_bin_name_reads_alternate_manifest_formats() {
    for basename in ["package.json5", "package.yaml"] {
        let dir = cached_dir_with_manifest(
            "@scope/cli",
            basename,
            serde_json::json!({
                "name": "@scope/cli",
                "version": "1.0.0",
                "bin": { "tool": "bin/tool.js" },
            }),
        );
        assert_eq!(get_bin_name(dir.path()).expect("bin name"), "tool", "{basename}");
    }
}

#[test]
fn get_bin_name_keeps_the_dlx_read_manifest_diagnostic() {
    let dir = tempdir().expect("temp dir");
    fs::write(
        dir.path().join("package.json"),
        serde_json::json!({ "dependencies": { "@scope/cli": "1.0.0" } }).to_string(),
    )
    .expect("write root manifest");

    let error = get_bin_name(dir.path()).expect_err("a missing installed manifest must fail");
    assert!(matches!(error, DlxError::ReadManifest { .. }), "{error:?}");
    let code = miette::Diagnostic::code(&error).map(|code| code.to_string());
    assert_eq!(
        code.as_deref(),
        Some("ERR_PNPM_CLI_DLX_READ_MANIFEST"),
        "the dlx diagnostic code is part of the public error contract",
    );
}

#[test]
fn get_bin_name_names_the_alternate_manifest_it_cannot_parse() {
    let dir = cached_dir_with_manifest("cli", "package.yaml", serde_json::json!([]));
    let error = get_bin_name(dir.path()).expect_err("a manifest must be an object");
    let DlxError::ReadManifest { path, .. } = error else { panic!("{error:?}") };
    assert!(path.ends_with("package.yaml"), "{path}");
}

#[test]
fn get_bin_name_errors_when_no_dependency() {
    let dir = tempdir().expect("temp dir");
    fs::write(dir.path().join("package.json"), serde_json::json!({}).to_string())
        .expect("write manifest");
    assert!(matches!(get_bin_name(dir.path()), Err(DlxError::NoDep)));
}

#[test]
fn get_bin_name_picks_the_first_declared_of_aliased_bins() {
    let dir = cached_dir_with(
        "@scope/cli",
        serde_json::json!({
            "name": "@scope/cli",
            "version": "1.0.0",
            "bin": { "tool": "./bin/tool.js", "legacy-tool": "bin/tool.js" },
        }),
    );
    assert_eq!(get_bin_name(dir.path()).expect("bin name"), "tool");
}

#[test]
fn get_bin_name_prefers_the_scopeless_match_among_aliased_bins() {
    let dir = cached_dir_with(
        "@scope/tool",
        serde_json::json!({
            "name": "@scope/tool",
            "version": "1.0.0",
            "bin": { "other": "tool.js", "tool": "tool.js" },
        }),
    );
    assert_eq!(get_bin_name(dir.path()).expect("bin name"), "tool");
}

#[test]
fn get_bin_name_errors_when_only_some_bins_are_aliases() {
    let dir = cached_dir_with(
        "multi",
        serde_json::json!({
            "name": "multi",
            "version": "1.0.0",
            "bin": { "one": "one.js", "uno": "one.js", "two": "two.js" },
        }),
    );
    assert!(matches!(get_bin_name(dir.path()), Err(DlxError::MultipleBins { .. })));
}

#[test]
fn get_bin_name_errors_on_ambiguous_bins() {
    let dir = cached_dir_with(
        "multi",
        serde_json::json!({
            "name": "multi",
            "version": "1.0.0",
            "bin": { "one": "one.js", "two": "two.js" },
        }),
    );
    assert!(matches!(get_bin_name(dir.path()), Err(DlxError::MultipleBins { .. })));
}

/// A dlx-installed runtime (`pnpm dlx node@runtime:<version>`) is recorded
/// in the cache manifest as `engines.runtime` by the manifest writer's
/// round-trip, not under `dependencies`, the installed package must still
/// be found there.
#[test]
fn get_bin_name_finds_a_runtime_recorded_as_engines_runtime() {
    let dir = tempdir().expect("temp dir");
    fs::write(
        dir.path().join("package.json"),
        serde_json::json!({
            "name": "dlx",
            "version": "0.0.0",
            "dependencies": {},
            "engines": {
                "runtime": { "name": "node", "version": "26.4.0", "onFail": "download" },
            },
        })
        .to_string(),
    )
    .expect("write root manifest");
    write_pkg(
        dir.path(),
        "node",
        serde_json::json!({ "name": "node", "version": "26.4.0", "bin": { "node": "bin/node" } }),
    );
    assert_eq!(get_bin_name(dir.path()).expect("bin name"), "node");
}

/// The command word decides whether dlx provisions a tool or installs a
/// package. Only the names pnpm actually manages are routed away from the
/// ordinary path.
#[test]
fn only_managed_tools_are_provisioned_by_name() {
    use super::provision::{
        parse_package_manager_spec,
        parse_runtime_spec,
    };
    use crate::engine_pm::channel::PackageManager;

    assert_eq!(parse_package_manager_spec("yarn@4"), Some((PackageManager::Yarn, "4")));
    assert_eq!(parse_package_manager_spec("npm"), Some((PackageManager::Npm, "latest")));
    assert_eq!(parse_package_manager_spec("typescript@5"), None);
    // A scoped package's leading `@` is not a version separator.
    assert_eq!(parse_package_manager_spec("@yarnpkg/cli-dist@4.9.2"), None);

    assert_eq!(parse_runtime_spec("node@22"), Some(("node", "22")));
    assert_eq!(parse_runtime_spec("deno"), Some(("deno", "latest")));
    assert_eq!(parse_runtime_spec("nodemon@3"), None);
    assert_eq!(parse_runtime_spec("node@runtime:22"), Some(("node", "22")));
    assert_eq!(parse_runtime_spec("node@tool:22"), Some(("node", "22")));
    assert_eq!(parse_runtime_spec("bun@tool:1.3"), Some(("bun", "1.3")));
    assert_eq!(parse_package_manager_spec("bun@tool:1.3"), None);
    assert_eq!(parse_package_manager_spec("yarn@tool:4"), Some((PackageManager::Yarn, "4")));
    assert_eq!(parse_package_manager_spec("yarn@runtime:6"), Some((PackageManager::Yarn, "6")));
    assert_eq!(parse_package_manager_spec("npm@tool:11"), None);

    // A specifier that locates a package names what to install, whether it
    // spells out a protocol or uses the GitHub shorthand.
    assert_eq!(parse_package_manager_spec("yarn@npm:@yarnpkg/cli-dist@4.9.2"), None);
    assert_eq!(parse_package_manager_spec("yarn@yarnpkg/berry"), None);
    assert_eq!(parse_package_manager_spec("yarn@yarnpkg/berry#main"), None);
    assert_eq!(parse_runtime_spec("node@github:nodejs/node"), None);
    assert_eq!(parse_runtime_spec("node@nodejs/node"), None);

    // `--package` names the engine, and the command names which of its
    // bins to run: every one the channel table publishes qualifies.
    assert!(PackageManager::Npm.bins().contains(&"npx"));
    assert!(PackageManager::Yarn.bins().contains(&"yarnpkg"));
    assert!(!PackageManager::Npm.bins().contains(&"yarn"));
}

#[cfg(windows)]
#[test]
fn clean_expired_dlx_cache_does_not_follow_a_junction_root() {
    let dir = tempdir().expect("temp dir");
    let outside = tempdir().expect("outside temp dir");
    let outside_entry = outside.path().join("key").join("1-1");
    fs::create_dir_all(&outside_entry).expect("create the outside entry");
    create_junction(outside.path(), &dir.path().join("dlx"));

    clean_expired_dlx_cache(dir.path(), 0, SystemTime::now()).expect("clean the dlx cache");

    assert!(outside_entry.exists(), "a junction root must not lead cleanup outside the cache");
}

#[cfg(windows)]
fn create_junction(target: &Path, link: &Path) {
    let output = std::process::Command::new("cmd")
        .with_args(["/d", "/c", "mklink", "/J"])
        .with_arg(link)
        .with_arg(target)
        .output()
        .expect("create a junction");
    assert!(output.status.success(), "mklink failed: {output:?}");
}

#[cfg(windows)]
#[test]
fn clean_expired_dlx_cache_reclaims_orphans_beside_a_pkg_junction() {
    let dir = tempdir().expect("temp dir");
    let orphan = prepare_dir(dir.path(), "key", "1-1");
    std::thread::sleep(Duration::from_secs(1));
    let current = prepare_dir(dir.path(), "key", "2-2");
    let link = entry_dir(dir.path(), "key").join("pkg");
    create_junction(&current, &link);
    let now = link_mtime(dir.path(), "key") + Duration::from_mins(7);

    clean_expired_dlx_cache(dir.path(), 7, now).expect("clean the dlx cache");

    assert!(current.exists(), "the current junction target must survive");
    assert!(!orphan.exists(), "the expired orphan beside a junction must be reclaimed");
}

#[cfg(windows)]
#[test]
fn get_valid_cache_dir_accepts_a_junction() {
    let dir = tempdir().expect("temp dir");
    let current = prepare_dir(dir.path(), "key", "1-1");
    let link = entry_dir(dir.path(), "key").join("pkg");
    create_junction(&current, &link);

    assert_eq!(
        get_valid_cache_dir(&link, 7, SystemTime::now()),
        Some(dunce::canonicalize(current).expect("canonical cache path")),
    );
}

#[test]
fn create_cache_key_changes_with_ignore_scripts() {
    let pkgs = ["cowsay".to_string()];
    let registries = regs("https://registry.npmjs.org/");
    let default_key = create_cache_key(&CacheKeyInputs::new(&pkgs, &registries));
    let ignored_policy_key = create_cache_key(&CacheKeyInputs {
        policy: CachePolicyInputs { ignore_scripts: true, ..CachePolicyInputs::default() },
        ..CacheKeyInputs::new(&pkgs, &registries)
    });
    assert_ne!(ignored_policy_key, default_key, "ignoreScripts=true must not share the built key");

    let mut config = Config::default();
    let config_default_key = create_cache_key(&CacheKeyInputs {
        policy: CachePolicyInputs::from_config(&config),
        ..CacheKeyInputs::new(&pkgs, &registries)
    });
    config.ignore_scripts = true;
    let config_ignored_key = create_cache_key(&CacheKeyInputs {
        policy: CachePolicyInputs::from_config(&config),
        ..CacheKeyInputs::new(&pkgs, &registries)
    });
    assert_ne!(config_ignored_key, config_default_key);
}

#[test]
fn resolve_local_package_spec_anchors_dot_relative_specs_against_caller_dir() {
    use crate::cli_args::package_spec::resolve_local_package_spec;

    let caller = Path::new("/caller/sub");
    assert_eq!(
        resolve_local_package_spec("./my-cli", caller),
        pnpm_fs::lexical_normalize(&caller.join("my-cli")).display().to_string(),
    );
    assert_eq!(
        resolve_local_package_spec("../my-cli.tgz", caller),
        pnpm_fs::lexical_normalize(Path::new("/caller/my-cli.tgz")).display().to_string(),
    );
    assert_eq!(
        resolve_local_package_spec("file:./my-cli", caller),
        format!("file:{}", pnpm_fs::lexical_normalize(&caller.join("my-cli")).display()),
    );
    assert_eq!(
        resolve_local_package_spec("my-alias@file:./my-cli", caller),
        format!("my-alias@file:{}", pnpm_fs::lexical_normalize(&caller.join("my-cli")).display()),
    );
    assert_eq!(resolve_local_package_spec("cowsay@1.0.0", caller), "cowsay@1.0.0");
    assert_eq!(
        resolve_local_package_spec("http://127.0.0.1:8080/my-cli.tgz", caller),
        "http://127.0.0.1:8080/my-cli.tgz",
    );
    #[cfg(windows)]
    {
        let win_caller = Path::new(r"C:\caller\sub");
        assert_eq!(resolve_local_package_spec(r".\my-cli", win_caller), r"C:\caller\sub\my-cli");
        assert_eq!(
            resolve_local_package_spec(r"..\my-cli.tgz", win_caller),
            r"C:\caller\my-cli.tgz",
        );
        assert_eq!(
            resolve_local_package_spec(r"my-alias@file:.\my-cli", win_caller),
            r"my-alias@file:C:\caller\sub\my-cli",
        );
    }
}
