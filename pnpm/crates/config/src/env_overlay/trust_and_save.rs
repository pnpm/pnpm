//! The trust, init, verification, and save settings of the environment overlay.

use super::{
    parse::{
        parse_json,
        parse_json_or_string,
    },
    string_reader::StringReader,
};
use crate::{
    AuditLevel,
    CatalogMode,
    InitType,
    PmOnFail,
    ResolutionMode,
    SaveWorkspaceProtocol,
    TrustPolicy,
    VerifyDepsBeforeRun,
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
        settings.flatten_age_policy();
        string_field!(settings, reader, reference_time, "REFERENCE_TIME");
        json_field!(settings, reader, trust_lockfile, "TRUST_LOCKFILE");
        enum_field!(settings, reader, trust_policy, "TRUST_POLICY", TrustPolicy);
        enum_field!(settings, reader, pm_on_fail, "PM_ON_FAIL", PmOnFail);
    }

    pub(super) fn read_init_env(&mut self, reader: &StringReader<'_>) {
        let settings = self;
        json_field!(settings, reader, init_package_manager, "INIT_PACKAGE_MANAGER");
        enum_field!(settings, reader, init_type, "INIT_TYPE", InitType);
        string_field!(settings, reader, init_author_name, "INIT_AUTHOR_NAME");
        string_field!(settings, reader, init_author_email, "INIT_AUTHOR_EMAIL");
        string_field!(settings, reader, init_author_url, "INIT_AUTHOR_URL");
        string_field!(settings, reader, init_license, "INIT_LICENSE");
        string_field!(settings, reader, init_version, "INIT_VERSION");
    }

    pub(super) fn read_verification_env(&mut self, reader: &StringReader<'_>) {
        let settings = self;
        // pnpm applies this env var on presence alone (`!= null`) and
        // assigns the raw value without validation, so presence always
        // overrides the other config layers: an empty value assigns an
        // empty string (falsy there, the gate is off) and an
        // unrecognized value is truthy, the check runs but matches no
        // action. `value` filters empty values, so read the raw one.
        if let Some(s) = reader.value_allow_empty("VERIFY_DEPS_BEFORE_RUN") {
            settings.verify_deps_before_run = Some(if s.is_empty() {
                VerifyDepsBeforeRun::False
            } else {
                parse_json_or_string::<VerifyDepsBeforeRun>(&s).unwrap_or(VerifyDepsBeforeRun::True)
            });
        }
    }

    pub(super) fn read_save_env(&mut self, reader: &StringReader<'_>) {
        let settings = self;
        enum_field!(settings, reader, audit_level, "AUDIT_LEVEL", AuditLevel);
        json_field!(settings, reader, audit_config, "AUDIT_CONFIG");
        json_field!(settings, reader, trust_policy_exclude, "TRUST_POLICY_EXCLUDE");
        json_field!(settings, reader, trust_policy_exclude_prune, "TRUST_POLICY_EXCLUDE_PRUNE");
        json_field!(settings, reader, trust_policy_ignore_after, "TRUST_POLICY_IGNORE_AFTER");
        enum_field!(settings, reader, resolution_mode, "RESOLUTION_MODE", ResolutionMode);
        enum_field!(settings, reader, catalog_mode, "CATALOG_MODE", CatalogMode);
        string_field!(settings, reader, save_catalog_name, "SAVE_CATALOG_NAME");
        string_field!(settings, reader, tag, "TAG");
        if let Some(save_prefix) = reader.value_allow_empty("SAVE_PREFIX") {
            settings.save_prefix = Some(save_prefix);
        }
        json_field!(settings, reader, save_exact, "SAVE_EXACT");
        json_field!(settings, reader, save_peer, "SAVE_PEER");
        json_field!(settings, reader, save_types, "SAVE_TYPES");
        enum_field!(
            settings,
            reader,
            save_workspace_protocol,
            "SAVE_WORKSPACE_PROTOCOL",
            SaveWorkspaceProtocol
        );
        json_field!(settings, reader, registry_supports_time_field, "REGISTRY_SUPPORTS_TIME_FIELD");
        json_field!(settings, reader, allowed_deprecated_versions, "ALLOWED_DEPRECATED_VERSIONS");
        json_field!(settings, reader, update_config, "UPDATE_CONFIG");
        json_field!(settings, reader, peer_dependency_rules, "PEER_DEPENDENCY_RULES");
    }
}
