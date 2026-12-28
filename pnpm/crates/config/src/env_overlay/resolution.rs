//! The peer and resolution settings of the environment overlay.

use super::{
    parse::{
        parse_json,
        parse_json_or_string,
    },
    string_reader::StringReader,
};
use crate::{
    HoistingLimits,
    LinkWorkspacePackages,
    PmOnFail,
    TrustPolicy,
    TrustSettings,
    WorkspaceSettings,
};

impl WorkspaceSettings {
    pub(super) fn read_trust_env(&mut self, reader: &StringReader<'_>) {
        let settings = self;
        string_field!(settings, reader, cache_dir, "CACHE_DIR");
        json_field!(settings, reader, dlx_cache_max_age, "DLX_CACHE_MAX_AGE");
        json_field!(settings, reader, minimum_release_age, "MINIMUM_RELEASE_AGE");
        json_field!(settings, reader, minimum_release_age_exclude, "MINIMUM_RELEASE_AGE_EXCLUDE");
        json_field!(
            settings,
            reader,
            minimum_release_age_exclude_prune,
            "MINIMUM_RELEASE_AGE_EXCLUDE_PRUNE"
        );
        json_field!(
            settings,
            reader,
            minimum_release_age_ignore_missing_time,
            "MINIMUM_RELEASE_AGE_IGNORE_MISSING_TIME"
        );
        json_field!(settings, reader, minimum_release_age_strict, "MINIMUM_RELEASE_AGE_STRICT");
        settings.age_policy =
            reader.value("AGE_POLICY").and_then(|value| parse_json_or_string(&value));
        string_field!(settings, reader, reference_time, "REFERENCE_TIME");
        json_field!(settings, reader, trust_lockfile, "TRUST_LOCKFILE");
        json_field!(settings, reader, trust_policy_exclude, "TRUST_POLICY_EXCLUDE");
        json_field!(settings, reader, trust_policy_exclude_prune, "TRUST_POLICY_EXCLUDE_PRUNE");
        json_field!(settings, reader, trust_policy_ignore_after, "TRUST_POLICY_IGNORE_AFTER");
        settings.trust_policy = reader
            .value("TRUST_POLICY")
            .and_then(|value| {
                parse_json_or_string::<TrustPolicy>(&value)
                    .map(Into::into)
                    .or_else(|| parse_json::<TrustSettings>(&value).map(Into::into))
            });
        enum_field!(settings, reader, pm_on_fail, "PM_ON_FAIL", PmOnFail);
    }

    pub(super) fn read_peer_env(&mut self, reader: &StringReader<'_>) {
        let settings = self;
        json_field!(settings, reader, auto_install_peers, "AUTO_INSTALL_PEERS");
        json_field!(
            settings,
            reader,
            auto_install_peers_from_highest_match,
            "AUTO_INSTALL_PEERS_FROM_HIGHEST_MATCH"
        );
        json_field!(settings, reader, dedupe_peer_dependents, "DEDUPE_PEER_DEPENDENTS");
        json_field!(settings, reader, dedupe_peers, "DEDUPE_PEERS");
        json_field!(settings, reader, strict_peer_dependencies, "STRICT_PEER_DEPENDENCIES");
        json_field!(settings, reader, add_missing_peer_types, "ADD_MISSING_PEER_TYPES");
        json_field!(
            settings,
            reader,
            resolve_peers_from_workspace_root,
            "RESOLVE_PEERS_FROM_WORKSPACE_ROOT"
        );
        json_field!(
            settings,
            reader,
            project_scoped_optional_peers,
            "PROJECT_SCOPED_OPTIONAL_PEERS"
        );
    }

    pub(super) fn read_resolution_env(&mut self, reader: &StringReader<'_>) {
        let settings = self;
        json_field!(settings, reader, exclude_links_from_lockfile, "EXCLUDE_LINKS_FROM_LOCKFILE");
        json_field!(settings, reader, optimistic_repeat_install, "OPTIMISTIC_REPEAT_INSTALL");
        json_field!(settings, reader, hoist_workspace_packages, "HOIST_WORKSPACE_PACKAGES");
        json_field!(settings, reader, extend_node_path, "EXTEND_NODE_PATH");
        enum_field!(
            settings,
            reader,
            link_workspace_packages,
            "LINK_WORKSPACE_PACKAGES",
            LinkWorkspacePackages
        );
        json_field!(settings, reader, inject_workspace_packages, "INJECT_WORKSPACE_PACKAGES");
        enum_field!(settings, reader, hoisting_limits, "HOISTING_LIMITS", HoistingLimits);
        json_field!(settings, reader, external_dependencies, "EXTERNAL_DEPENDENCIES");
        json_field!(settings, reader, auto_dedupe, "AUTO_DEDUPE");
        json_field!(settings, reader, dedupe_direct_deps, "DEDUPE_DIRECT_DEPS");
        json_field!(settings, reader, prefer_workspace_packages, "PREFER_WORKSPACE_PACKAGES");
        json_field!(settings, reader, dedupe_injected_deps, "DEDUPE_INJECTED_DEPS");
        json_field!(settings, reader, ignore_compatibility_db, "IGNORE_COMPATIBILITY_DB");
        json_field!(settings, reader, block_exotic_subdeps, "BLOCK_EXOTIC_SUBDEPS");
        json_field!(settings, reader, warn_unused_overrides, "WARN_UNUSED_OVERRIDES");
        json_field!(settings, reader, verify_store_integrity, "VERIFY_STORE_INTEGRITY");
        json_field!(
            settings,
            reader,
            strict_store_pkg_content_check,
            "STRICT_STORE_PKG_CONTENT_CHECK"
        );
        json_field!(settings, reader, include_workspace_root, "INCLUDE_WORKSPACE_ROOT");
        json_field!(settings, reader, fail_if_no_match, "FAIL_IF_NO_MATCH");
        json_field!(settings, reader, ignore_workspace_cycles, "IGNORE_WORKSPACE_CYCLES");
        json_field!(settings, reader, disallow_workspace_cycles, "DISALLOW_WORKSPACE_CYCLES");
        json_field!(settings, reader, frozen_store, "FROZEN_STORE");
        json_field!(settings, reader, side_effects_cache, "SIDE_EFFECTS_CACHE");
        json_field!(settings, reader, side_effects_cache_readonly, "SIDE_EFFECTS_CACHE_READONLY");
    }
}
