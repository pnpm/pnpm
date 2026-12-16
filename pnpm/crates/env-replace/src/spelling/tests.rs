use super::pick_spelling;
use pretty_assertions::assert_eq;

const SPELLINGS: [&str; 2] = ["pnpm_config_store_dir", "PNPM_CONFIG_STORE_DIR"];

fn pick(values: [Option<&str>; 2], env_names: &[&str]) -> Option<(&'static str, String)> {
    pick_spelling(SPELLINGS, values.map(|value| value.map(str::to_owned)), || env_names.to_vec())
}

#[test]
fn later_spelling_in_the_environment_wins() {
    assert_eq!(
        pick(
            [Some("/lower"), Some("/upper")],
            &["pnpm_config_store_dir", "HOME", "PNPM_CONFIG_STORE_DIR"]
        ),
        Some(("PNPM_CONFIG_STORE_DIR", "/upper".to_owned())),
    );
    assert_eq!(
        pick([Some("/lower"), Some("/upper")], &["PNPM_CONFIG_STORE_DIR", "pnpm_config_store_dir"]),
        Some(("pnpm_config_store_dir", "/lower".to_owned())),
    );
}

#[test]
fn a_single_set_spelling_wins_without_listing_the_environment() {
    let unlisted = || -> Vec<&str> { panic!("the environment should not be listed") };
    assert_eq!(
        pick_spelling(SPELLINGS, [None, Some(1)], unlisted),
        Some(("PNPM_CONFIG_STORE_DIR", 1)),
    );
    assert_eq!(
        pick_spelling(SPELLINGS, [Some(1), None], unlisted),
        Some(("pnpm_config_store_dir", 1)),
    );
    assert_eq!(
        pick_spelling(SPELLINGS, [Some(1), Some(1)], unlisted),
        Some(("pnpm_config_store_dir", 1)),
    );
    assert_eq!(pick_spelling::<i32, &str, Vec<&str>>(SPELLINGS, [None, None], unlisted), None);
}

#[test]
fn first_spelling_wins_when_the_environment_lists_neither() {
    assert_eq!(
        pick([Some("/lower"), Some("/upper")], &[]),
        Some(("pnpm_config_store_dir", "/lower".to_owned())),
    );
}
