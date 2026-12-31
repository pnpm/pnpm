use super::super::settings::WorkspaceSettings;
use crate::Config;
use pnpm_workspace::map_settings::UnusedEntryPolicy;
use std::path::Path;

#[test]
fn audit_unused_resolves_one_policy_per_source() {
    let mut config = Config::new();
    assert_eq!(config.resolved_audit_settings(), None);
    for (fields, policy, expected) in [
        ("unused: warn", UnusedEntryPolicy::Warn, serde_json::json!({"unused":"warn"})),
        ("ignorePrune: true", UnusedEntryPolicy::Prune, serde_json::json!({"ignorePrune":true})),
        (
            "unused: ignore, ignorePrune: true",
            UnusedEntryPolicy::Ignore,
            serde_json::json!({"unused":"ignore"}),
        ),
        (
            "level: high",
            UnusedEntryPolicy::Ignore,
            serde_json::json!({"level":"high","unused":"ignore"}),
        ),
    ] {
        let settings: WorkspaceSettings =
            serde_saphyr::from_str(&format!("audit: {{{fields}}}")).unwrap();
        settings.apply_to(&mut config, Path::new("/irrelevant"));
        assert_eq!(config.audit_cleanup.map(UnusedEntryPolicy::from), Some(policy));
        assert_eq!(serde_json::to_value(config.resolved_audit_settings()).unwrap(), expected);
    }
}

#[test]
fn audit_unused_rejects_unknown_modes_and_booleans() {
    for mode in ["remove", "true", "false"] {
        assert!(
            serde_saphyr::from_str::<WorkspaceSettings>(&format!("audit: {{unused: {mode}}}"))
                .is_err(),
        );
    }
}
