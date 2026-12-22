use super::{
    ConfigEnvVar,
    EmptyEnvValue,
    read_pnpm_config_env,
};
use crate::api::EnvVar;
use pretty_assertions::assert_eq;

macro_rules! ordered_env {
    ($name:ident, $entries:expr) => {
        struct $name;
        impl EnvVar for $name {
            fn var(name: &str) -> Option<String> {
                let entries: &[(&str, &str)] = $entries;
                entries
                    .iter()
                    .find(|(key, _)| *key == name)
                    .map(|(_, value)| (*value).to_owned())
            }
            fn vars() -> Vec<(String, String)> {
                let entries: &[(&str, &str)] = $entries;
                entries
                    .iter()
                    .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
                    .collect()
            }
        }
    };
}

fn value<Sys: EnvVar>(empty: EmptyEnvValue) -> Option<String> {
    read_pnpm_config_env::<Sys>("store_dir", empty).map(|var| var.value)
}

#[test]
fn later_variable_wins_whichever_spelling_it_uses() {
    ordered_env!(
        UpperLast,
        &[("pnpm_config_store_dir", "/lower"), ("PNPM_CONFIG_STORE_DIR", "/upper")]
    );
    ordered_env!(
        LowerLast,
        &[("PNPM_CONFIG_STORE_DIR", "/upper"), ("pnpm_config_store_dir", "/lower")]
    );
    assert_eq!(
        read_pnpm_config_env::<UpperLast>("store_dir", EmptyEnvValue::Unset),
        Some(ConfigEnvVar { name: "PNPM_CONFIG_STORE_DIR".to_owned(), value: "/upper".to_owned() }),
    );
    assert_eq!(value::<LowerLast>(EmptyEnvValue::Unset).as_deref(), Some("/lower"));
}

#[test]
fn either_spelling_alone_is_read() {
    ordered_env!(Lower, &[("pnpm_config_store_dir", "/lower")]);
    ordered_env!(Upper, &[("PNPM_CONFIG_STORE_DIR", "/upper")]);
    ordered_env!(Neither, &[]);
    assert_eq!(value::<Lower>(EmptyEnvValue::Unset).as_deref(), Some("/lower"));
    assert_eq!(value::<Upper>(EmptyEnvValue::Unset).as_deref(), Some("/upper"));
    assert_eq!(value::<Neither>(EmptyEnvValue::Unset), None);
}

#[test]
fn empty_variable_is_skipped_when_empty_means_unset() {
    ordered_env!(
        EmptyUpperLast,
        &[("pnpm_config_store_dir", "/lower"), ("PNPM_CONFIG_STORE_DIR", "")]
    );
    ordered_env!(
        EmptyLowerLast,
        &[("PNPM_CONFIG_STORE_DIR", "/upper"), ("pnpm_config_store_dir", "")]
    );
    ordered_env!(OnlyEmpty, &[("PNPM_CONFIG_STORE_DIR", "")]);
    assert_eq!(value::<EmptyUpperLast>(EmptyEnvValue::Unset).as_deref(), Some("/lower"));
    assert_eq!(value::<EmptyLowerLast>(EmptyEnvValue::Unset).as_deref(), Some("/upper"));
    assert_eq!(value::<OnlyEmpty>(EmptyEnvValue::Unset), None);
}

#[test]
fn later_empty_variable_wins_when_empty_is_a_value() {
    ordered_env!(
        EmptyUpperLast,
        &[("pnpm_config_store_dir", "/lower"), ("PNPM_CONFIG_STORE_DIR", "")]
    );
    ordered_env!(
        EmptyUpperFirst,
        &[("PNPM_CONFIG_STORE_DIR", ""), ("pnpm_config_store_dir", "/lower")]
    );
    assert_eq!(value::<EmptyUpperLast>(EmptyEnvValue::Value).as_deref(), Some(""));
    assert_eq!(value::<EmptyUpperFirst>(EmptyEnvValue::Value).as_deref(), Some("/lower"));
}
