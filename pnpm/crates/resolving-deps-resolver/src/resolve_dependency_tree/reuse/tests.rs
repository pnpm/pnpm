mod higher_direct_dep_version {
    use rustc_hash::FxHashMap as HashMap;

    use node_semver::{
        Range,
        Version,
    };

    use super::super::{
        super::workspace_ctx::{
            DirectDepVersion,
            DirectDepVersions,
        },
        higher_direct_dep_version,
    };

    /// `versions` as `<version>` or `<prefix>:<version>`.
    fn direct(name: &str, versions: &[&str]) -> DirectDepVersions {
        let parsed = versions
            .iter()
            .map(|raw| pinned(raw))
            .collect();
        HashMap::from_iter([(name.to_string(), parsed)])
    }

    /// `raw` as `<version>` from the default registry, or `<registry>:<version>`.
    fn pinned(raw: &str) -> DirectDepVersion {
        let (registry, version) = raw
            .split_once(':')
            .unwrap_or(("default", raw));
        DirectDepVersion {
            registry: format!("https://{registry}.test/"),
            version: version.parse().expect("parse version"),
        }
    }

    fn ver(raw: &str) -> Version {
        raw.parse().expect("parse version")
    }

    fn range(raw: &str) -> Range {
        raw.parse().expect("parse range")
    }

    #[test]
    fn picks_the_highest_in_range_version_above_the_pin() {
        let direct = direct("foo", &["1.1.0", "1.5.0", "2.0.0"]);
        assert_eq!(
            higher_direct_dep_version(Some(&direct), "foo", &pinned("1.0.0"), &range("^1.0.0")),
            Some(ver("1.5.0")),
        );
    }

    #[test]
    fn none_when_no_direct_version_is_higher() {
        let direct = direct("foo", &["1.0.0"]);
        assert!(
            higher_direct_dep_version(Some(&direct), "foo", &pinned("1.0.0"), &range("^1.0.0"))
                .is_none(),
        );
    }

    #[test]
    fn does_not_refresh_a_prerelease_onto_a_stable_range() {
        // Matches pnpm's `semver.satisfies(.., true)`: a prerelease does not
        // satisfy a range that doesn't admit prereleases, so no refresh.
        let direct = direct("foo", &["1.2.0-beta.1"]);
        assert!(
            higher_direct_dep_version(Some(&direct), "foo", &pinned("1.0.0"), &range("^1.0.0"))
                .is_none(),
        );
    }

    /// A direct dependency from another registry does not refresh the pin,
    /// which that registry may not serve.
    #[test]
    fn refreshes_only_onto_a_version_from_the_pinned_registry() {
        let direct = direct("foo", &["1.1.0", "public:1.2.0"]);
        assert_eq!(
            higher_direct_dep_version(
                Some(&direct),
                "foo",
                &pinned("public:1.0.0"),
                &range("^1.0.0")
            ),
            Some(ver("1.2.0")),
        );
        assert_eq!(
            higher_direct_dep_version(Some(&direct), "foo", &pinned("1.0.0"), &range("^1.0.0")),
            Some(ver("1.1.0")),
        );
        let other_registry_only = direct_only("foo", "1.1.0");
        assert!(
            higher_direct_dep_version(
                Some(&other_registry_only),
                "foo",
                &pinned("public:1.0.0"),
                &range("^1.0.0")
            )
            .is_none(),
        );
    }

    fn direct_only(name: &str, version: &str) -> DirectDepVersions {
        direct(name, &[version])
    }

    #[test]
    fn refreshes_a_prerelease_when_the_range_admits_it() {
        let direct = direct("foo", &["1.2.0-beta.1"]);
        assert_eq!(
            higher_direct_dep_version(Some(&direct), "foo", &pinned("1.0.0"), &range(">=1.2.0-0")),
            Some(ver("1.2.0-beta.1")),
        );
    }
}

mod real_package_name_of {
    use super::super::real_package_name_of;

    #[test]
    fn returns_none_when_bare_specifier_is_missing() {
        assert_eq!(real_package_name_of(Some("foo"), None).as_deref(), None);
    }

    #[test]
    fn falls_back_to_alias_for_plain_dep() {
        assert_eq!(real_package_name_of(Some("foo"), Some("^1.0.0")).as_deref(), Some("foo"));
    }

    #[test]
    fn falls_back_to_none_when_alias_is_missing_for_plain_dep() {
        assert_eq!(real_package_name_of(None, Some("^1.0.0")).as_deref(), None);
    }

    #[test]
    fn parses_real_name_from_npm_alias_with_version_range() {
        // Update targeting is keyed by the real name (matches the depPath
        // recorded in the lockfile, not the install alias).
        assert_eq!(real_package_name_of(Some("foo"), Some("npm:bar@^4")).as_deref(), Some("bar"));
    }

    #[test]
    fn parses_real_name_from_npm_alias_without_version() {
        assert_eq!(real_package_name_of(Some("foo"), Some("npm:bar")).as_deref(), Some("bar"));
    }

    #[test]
    fn parses_scoped_real_name_from_npm_alias() {
        // The `@` of the scope prefix sits at index 0, so the `idx >= 1`
        // guard skips it and the search finds the `@` separating name
        // from version.
        assert_eq!(
            real_package_name_of(Some("foo"), Some("npm:@scope/pkg@^4")).as_deref(),
            Some("@scope/pkg"),
        );
    }

    #[test]
    fn parses_scoped_real_name_from_npm_alias_without_version() {
        // Only one `@` (the scope marker) at index 0, which the
        // `idx >= 1` guard skips, the whole `rest` is the name.
        assert_eq!(
            real_package_name_of(Some("foo"), Some("npm:@scope/pkg")).as_deref(),
            Some("@scope/pkg"),
        );
    }

    #[test]
    fn returns_none_for_empty_npm_alias_target() {
        // Defensive: filtered out so the caller treats this as "not a
        // targeted update."
        assert_eq!(real_package_name_of(Some("foo"), Some("npm:")).as_deref(), None);
    }

    #[test]
    fn returns_alias_for_npm_range_form() {
        // `foo@npm:^1.0.0`: the body after `npm:` is a semver range,
        // not a name. The install alias `foo` is the real package
        // name, without this branch, the range string itself would
        // be returned as the name and update targeting would miss.
        assert_eq!(real_package_name_of(Some("foo"), Some("npm:^1.0.0")).as_deref(), Some("foo"));
    }

    #[test]
    fn returns_alias_for_npm_range_form_with_complex_range() {
        // The `npm:<range>` form supports any valid semver range in
        // the body, `>=1.0.0 <2.0.0`, `~1.2.3`, `1.x`, etc.
        assert_eq!(
            real_package_name_of(Some("foo"), Some("npm:>=1.0.0 <2.0.0")).as_deref(),
            Some("foo"),
        );
        assert_eq!(
            real_package_name_of(Some("foo"), Some("npm:bar@>=7.0.0 <8.0.0")).as_deref(),
            Some("bar"),
        );
    }

    #[test]
    fn folds_jsr_specifier_to_npm_registry_name_with_version_range() {
        // `foo@jsr:@foo/bar@^1`: install alias is `foo`, but the picker
        // and lockfile snapshots key on the folded npm registry name
        // (`@jsr/foo__bar`). Update targeting must match against this
        // folded name, not the original jsr name, or jsr deps would
        // never count as update targets.
        assert_eq!(
            real_package_name_of(Some("foo"), Some("jsr:@foo/bar@^1")).as_deref(),
            Some("@jsr/foo__bar"),
        );
    }

    #[test]
    fn folds_jsr_specifier_to_npm_registry_name_without_version() {
        // Default-tag form `jsr:@foo/bar`: still folds to `@jsr/foo__bar`.
        assert_eq!(
            real_package_name_of(Some("foo"), Some("jsr:@foo/bar")).as_deref(),
            Some("@jsr/foo__bar"),
        );
    }

    #[test]
    fn returns_none_for_unparsable_jsr_specifier() {
        // A `jsr:` specifier that the parser rejects (here: missing scope)
        // must not fall back to the install alias; otherwise a broken
        // jsr dep could match an update target by alias and wrongly be
        // treated as one.
        assert_eq!(real_package_name_of(Some("foo"), Some("jsr:foo@^1.0.0")).as_deref(), None);
    }
}

mod is_update_target {
    use pnpm_resolving_resolver_base::WantedDependency;

    use crate::{
        UpdateDepth,
        UpdateReuseScope,
        UpdateTargets,
        VersionLine,
        resolve_dependency_tree::update_scope::{
            UpdateScope,
            is_update_target,
        },
    };

    fn wanted_with(alias: Option<&str>, bare_specifier: Option<&str>) -> WantedDependency {
        WantedDependency {
            alias: alias.map(str::to_string),
            bare_specifier: bare_specifier.map(str::to_string),
            ..WantedDependency::default()
        }
    }

    fn except(names: &[&str]) -> UpdateReuseScope {
        UpdateReuseScope::Except(
            names
                .iter()
                .map(|name| ((*name).to_string(), None))
                .collect::<UpdateTargets>(),
        )
    }

    /// A selector that pinned an exact version, so the target is scoped to
    /// that version's line.
    fn except_line(name: &str, version: &str) -> UpdateReuseScope {
        UpdateReuseScope::Except(
            std::iter::once((name.to_string(), VersionLine::parse(version))).collect(),
        )
    }

    fn version(version: &str) -> node_semver::Version {
        version.parse().expect("parse version")
    }

    /// The scope of a `--depth Infinity` update, the default, under
    /// which every node is judged by name alone.
    fn unlimited(reuse: &UpdateReuseScope) -> UpdateScope<'_> {
        UpdateScope { reuse, max_depth: UpdateDepth::UNLIMITED }
    }

    #[test]
    fn returns_false_for_all_scope() {
        // `All` = install/add default: no package is targeted for update.
        assert!(!is_update_target(
            unlimited(&UpdateReuseScope::All),
            &wanted_with(Some("foo"), Some("^1.0.0")),
            None,
            0,
        ),);
    }

    #[test]
    fn returns_false_for_none_scope() {
        // `None` is the "no reuse" sentinel; same outcome as `All` here.
        assert!(!is_update_target(
            unlimited(&UpdateReuseScope::None),
            &wanted_with(Some("foo"), Some("^1.0.0")),
            None,
            0,
        ),);
    }

    #[test]
    fn returns_true_for_except_scope_when_targeted() {
        // `foo` is in the user's update target list → this resolution
        // carries `update_requested`.
        assert!(is_update_target(
            unlimited(&except(&["foo"])),
            &wanted_with(Some("foo"), Some("^1.0.0")),
            None,
            0,
        ),);
    }

    #[test]
    fn returns_false_for_except_scope_when_not_targeted() {
        // `foo` is not in the user's update target list.
        assert!(!is_update_target(
            unlimited(&except(&["bar"])),
            &wanted_with(Some("foo"), Some("^1.0.0")),
            None,
            0,
        ),);
    }

    #[test]
    fn matches_real_name_for_npm_alias_target() {
        // The user updates `bar`, but the importer installed it under
        // alias `foo` via `foo@npm:bar@^4`. The real name `bar` is in
        // the target list, so the aliased dep counts as a target.
        assert!(is_update_target(
            unlimited(&except(&["bar"])),
            &wanted_with(Some("foo"), Some("npm:bar@^4")),
            None,
            0,
        ),);
    }

    #[test]
    fn a_pinned_selector_targets_only_its_version_line() {
        let reuse = except_line("foo", "1.2.3");

        assert!(is_update_target(
            unlimited(&reuse),
            &wanted_with(Some("foo"), Some("^1.0.0")),
            Some(&version("1.0.0")),
            0,
        ),);
        assert!(!is_update_target(
            unlimited(&reuse),
            &wanted_with(Some("foo"), Some("^2.0.0")),
            Some(&version("2.5.0")),
            0,
        ),);
    }

    #[test]
    fn a_pinned_zero_x_selector_targets_only_its_minor_line() {
        let reuse = except_line("foo", "0.2.5");

        assert!(is_update_target(
            unlimited(&reuse),
            &wanted_with(Some("foo"), Some("^0.2.0")),
            Some(&version("0.2.1")),
            0,
        ),);
        assert!(!is_update_target(
            unlimited(&reuse),
            &wanted_with(Some("foo"), Some("^0.3.0")),
            Some(&version("0.3.0")),
            0,
        ),);
    }

    #[test]
    fn a_pinned_selector_matches_an_edge_with_no_locked_version() {
        // Nothing to judge the line against yet, so the name decides,
        // as it does in pnpm's version-less `updateMatching` calls.
        assert!(is_update_target(
            unlimited(&except_line("foo", "1.2.3")),
            &wanted_with(Some("foo"), Some("^2.0.0")),
            None,
            0,
        ),);
    }

    #[test]
    fn returns_false_when_real_name_is_unrecoverable() {
        // Alias missing AND no bare_specifier pattern that yields a name.
        // Defensive: "not a targeted update" since we can't match.
        assert!(!is_update_target(unlimited(&except(&["foo"])), &wanted_with(None, None), None, 0));
    }

    #[test]
    fn depth_zero_targets_direct_dependencies_only() {
        let reuse = except(&["foo"]);
        let scope = UpdateScope { reuse: &reuse, max_depth: UpdateDepth::new(0) };
        let wanted = wanted_with(Some("foo"), Some("^1.0.0"));

        assert!(is_update_target(scope, &wanted, None, 0));
        assert!(!is_update_target(scope, &wanted, None, 1));
    }

    #[test]
    fn a_finite_depth_reaches_every_level_up_to_it() {
        let reuse = except(&["foo"]);
        let scope = UpdateScope { reuse: &reuse, max_depth: UpdateDepth::new(2) };
        let wanted = wanted_with(Some("foo"), Some("^1.0.0"));

        assert!(is_update_target(scope, &wanted, None, 2));
        assert!(!is_update_target(scope, &wanted, None, 3));
    }

    #[test]
    fn a_depth_no_graph_can_reach_is_unlimited() {
        let reuse = except(&["foo"]);
        let scope = UpdateScope { reuse: &reuse, max_depth: UpdateDepth::new(usize::MAX) };

        assert!(is_update_target(scope, &wanted_with(Some("foo"), Some("^1.0.0")), None, i32::MAX));
    }
}

mod pinned_specifier {
    use super::super::snapshot_children::pinned_specifier;
    use pnpm_lockfile::PkgNameVerPeer;

    fn pinned(alias: &str, key: &str) -> String {
        pinned_specifier(alias, &key.parse::<PkgNameVerPeer>().expect("parse snapshot key"))
    }

    #[test]
    fn an_unaliased_child_pins_the_version_alone() {
        assert_eq!(pinned("foo", "foo@1.0.0(peer@2.0.0)"), "1.0.0");
    }

    #[test]
    fn an_aliased_child_names_its_real_package() {
        assert_eq!(pinned("vite", "@scope/core@0.3.3(peer@2.0.0)"), "npm:@scope/core@0.3.3");
    }

    #[test]
    fn an_unaliased_named_registry_child_keeps_its_registry() {
        assert_eq!(pinned("foo", "foo@work:1.0.0(peer@2.0.0)"), "work:1.0.0");
    }

    #[test]
    fn an_aliased_named_registry_child_names_its_real_package() {
        assert_eq!(pinned("foo", "@scope/bar@work:1.0.0(peer@2.0.0)"), "work:@scope/bar@1.0.0");
    }
}

mod locked_manifest_stands_in {
    use pipe_trait::Pipe;
    use pnpm_lockfile::{
        Lockfile,
        PkgNameVerPeer,
    };
    use pnpm_resolving_resolver_base::{
        ResolveOptions,
        WantedDependency,
    };
    use std::{
        path::Path,
        sync::Arc,
    };

    use super::super::locked_manifest_stands_in;
    use crate::{
        UpdateReuseScope,
        WorkspaceLockfileReuse,
        resolve_dependency_tree::{
            TreeCtx,
            workspace_ctx::WorkspaceTreeCtx,
        },
    };

    /// `host` depends on `child`. `unrecorded` has no snapshot.
    const LOCKFILE: &str = "lockfileVersion: '9.0'
packages:
  host@1.0.0:
    resolution: {integrity: sha512-host}
  child@1.0.0:
    resolution: {integrity: sha512-child}
  unrecorded@1.0.0:
    resolution: {integrity: sha512-unrecorded}
snapshots:
  host@1.0.0:
    dependencies:
      child: 1.0.0
  child@1.0.0: {}
";

    fn stands_in(name: &str, reuse: WorkspaceLockfileReuse) -> bool {
        let manifest = serde_json::json!({ "name": name, "version": "1.0.0" });
        manifest_stands_in(name, &manifest, WorkspaceTreeCtx::default(), reuse)
    }

    fn manifest_stands_in(
        name: &str,
        manifest: &serde_json::Value,
        workspace: WorkspaceTreeCtx,
        reuse: WorkspaceLockfileReuse,
    ) -> bool {
        let lockfile = Lockfile::parse(LOCKFILE, Path::new("pnpm-lock.yaml"))
            .expect("parse the lockfile")
            .expect("the lockfile has content")
            .pipe(Arc::new);
        let workspace = workspace.with_lockfile_reuse(WorkspaceLockfileReuse {
            lockfile: Some(lockfile),
            ..reuse
        });
        let ctx = TreeCtx::with_workspace(Arc::new(workspace), ResolveOptions::default());
        let wanted = WantedDependency {
            alias: Some(name.to_string()),
            bare_specifier: Some("^1.0.0".to_string()),
            ..WantedDependency::default()
        };
        let key: PkgNameVerPeer = format!("{name}@1.0.0").parse().expect("parse the key");
        locked_manifest_stands_in(&ctx, &wanted, &key, &Arc::new(manifest.clone()))
    }

    /// An overrides hook that applies `rewrite` to `host`'s `dependencies`.
    fn overriding(
        rewrite: fn(&mut serde_json::Map<String, serde_json::Value>),
    ) -> WorkspaceTreeCtx {
        WorkspaceTreeCtx::default()
            .with_overrides_hook(Some(Arc::new(move |manifest| {
                let mut manifest = (*manifest).clone();
                rewrite(manifest["dependencies"].as_object_mut().expect("host has dependencies"));
                Arc::new(manifest)
            })))
    }

    #[test]
    fn an_override_has_to_keep_each_child_on_the_version_the_snapshot_pins() {
        let manifest = serde_json::json!({
            "name": "host",
            "version": "1.0.0",
            "dependencies": { "child": "1.0.0" },
        });
        let stands_in = |workspace| {
            manifest_stands_in("host", &manifest, workspace, WorkspaceLockfileReuse::default())
        };
        assert!(stands_in(overriding(|deps| deps["child"] = "^1.0.0".into())));
        assert!(!stands_in(overriding(|deps| deps["child"] = "2.0.0".into())));
        assert!(!stands_in(overriding(|deps| drop(deps.remove("child")))));
        assert!(!stands_in(overriding(|deps| drop(deps.insert(
            "unrecorded".into(),
            "1.0.0".into()
        )))));
    }

    #[test]
    fn a_hook_has_to_keep_the_peers_the_lockfile_records() {
        let manifest = serde_json::json!({
            "name": "host",
            "version": "1.0.0",
            "dependencies": { "child": "1.0.0" },
            "peerDependencies": { "peer": "^1.0.0" },
        });
        let workspace = |range: &'static str| {
            WorkspaceTreeCtx::default()
                .with_auto_install_peers(true)
                .with_overrides_hook(Some(Arc::new(move |manifest| {
                    let mut manifest = (*manifest).clone();
                    manifest["peerDependencies"]["peer"] = range.into();
                    Arc::new(manifest)
                })))
        };
        let stands_in = |range| {
            let reuse = WorkspaceLockfileReuse::default();
            manifest_stands_in("host", &manifest, workspace(range), reuse)
        };
        assert!(stands_in("^1.0.0"));
        assert!(!stands_in("^2.0.0"));
    }

    /// The walk merges a child listed in both maps into one edge.
    #[test]
    fn a_hook_may_list_a_pinned_child_in_both_dependency_maps() {
        let manifest = serde_json::json!({
            "name": "host",
            "version": "1.0.0",
            "dependencies": {},
            "optionalDependencies": { "child": "1.0.0" },
        });
        assert!(manifest_stands_in(
            "host",
            &manifest,
            overriding(|deps| drop(deps.insert("child".into(), "^1.0.0".into()))),
            WorkspaceLockfileReuse::default(),
        ));
    }

    #[test]
    fn a_reusable_lockfile_vouches_for_a_recorded_snapshot() {
        assert!(stands_in("host", WorkspaceLockfileReuse::default()));
    }

    #[test]
    fn a_lockfile_that_only_pins_versions_vouches_for_no_manifest() {
        let reuse = WorkspaceLockfileReuse { subtrees: false, ..Default::default() };
        assert!(!stands_in("host", reuse));
    }

    #[test]
    fn a_package_without_a_snapshot_has_no_recorded_children() {
        assert!(!stands_in("unrecorded", WorkspaceLockfileReuse::default()));
    }

    #[test]
    fn a_package_above_an_update_target_reads_its_own_manifest() {
        let targets =
            std::iter::once(("child".to_string(), None)).collect::<crate::UpdateTargets>();
        let reuse = || WorkspaceLockfileReuse {
            scope: UpdateReuseScope::Except(targets.clone()),
            ..Default::default()
        };
        assert!(!stands_in("host", reuse()));
        assert!(!stands_in("child", reuse()));
    }
}

mod hoisted_peer_providers {
    use super::super::{
        super::{
            tree_ctx::TreeCtx,
            workspace_ctx::WorkspaceTreeCtx,
        },
        ReuseSource,
    };
    use crate::WorkspaceLockfileReuse;
    use pnpm_lockfile::{
        Lockfile,
        LockfileEntries,
        PeerBindings,
        PkgNameVerPeer,
    };
    use pnpm_resolving_resolver_base::{
        ResolveOptions,
        WantedDependency,
    };
    use std::{
        path::Path,
        sync::Arc,
    };

    fn plugin_key() -> PkgNameVerPeer {
        let suffix = PeerBindings::Explicit(vec!["peer@1.0.0".to_string()])
            .to_suffix(1)
            .expect("hash the suffix");
        format!("plugin@1.0.0{suffix}").parse().expect("parse the key")
    }

    /// A lockfile whose plugin snapshot, always keyed by the hash of
    /// `peer@1.0.0`, records `peer` at `version`.
    fn lockfile(version: &str) -> Lockfile {
        let key = plugin_key();
        let reference = key.suffix.to_string();
        let content = format!(
            "\
lockfileVersion: '9.0'
importers:
  .:
    dependencies:
      plugin:
        specifier: 1.0.0
        version: {reference}
packages:
  plugin@1.0.0:
    resolution: {{integrity: sha512-plugin}}
    peerDependencies:
      peer: '*'
  peer@{version}:
    resolution: {{integrity: sha512-peer}}
snapshots:
  {key}:
    dependencies:
      peer: {version}
  peer@{version}: {{}}
",
        );
        Lockfile::parse(&content, Path::new("pnpm-lock.yaml"))
            .expect("parse the lockfile")
            .expect("the lockfile has content")
    }

    fn hoisted_peer_key(workspace: WorkspaceTreeCtx) -> Option<String> {
        let ctx = TreeCtx::with_workspace(Arc::new(workspace), ResolveOptions::default());
        let wanted = WantedDependency {
            alias: Some("peer".to_string()),
            bare_specifier: Some("*".to_string()),
            ..WantedDependency::default()
        };
        ReuseSource::HoistedPeer.current_pkg_key(&ctx, &wanted, None).map(|key| key.to_string())
    }

    fn workspace() -> WorkspaceTreeCtx {
        WorkspaceTreeCtx::default()
            .with_lockfile_reuse(WorkspaceLockfileReuse {
                lockfile: Some(Arc::new(lockfile("1.0.0"))),
                ..Default::default()
            })
    }

    /// The hash of the seeding lockfile cannot be recovered, so a lookup that
    /// repeats the recovery finds the peer and one that reuses it does not.
    #[test]
    fn lookups_reuse_the_providers_the_workspace_recovered() {
        assert_eq!(hoisted_peer_key(workspace()).as_deref(), Some("peer@1.0.0"));

        let seeded = workspace();
        let unrecoverable = lockfile("2.0.0");
        let bound = LockfileEntries::from(&unrecoverable)
            .own_peer_bindings(&plugin_key())
            .binds_with_cache(
                &"peer".parse().expect("parse the name"),
                &seeded.cache.lockfile_reuse.peer_providers,
            );
        assert!(!bound);
        assert_eq!(hoisted_peer_key(seeded), None);
    }
}
