use super::set_below_environment;
use pretty_assertions::assert_eq;
use serde_json::{
    Map,
    Value,
    json,
};

fn environment(settings: Value) -> Map<String, Value> {
    let Value::Object(settings) = settings else { panic!("an object") };
    settings
}

#[test]
fn an_env_member_keeps_the_rest_of_a_config_dependency_section() {
    let mut current = json!({ "audit": { "level": "critical" } });
    let environment = environment(json!({ "audit": { "level": "critical", "ignore": null } }));
    set_below_environment(
        &mut current,
        &environment,
        "audit".to_owned(),
        json!({ "level": "low", "ignore": ["GHSA-aaaa-bbbb-cccc"] }),
    );
    assert_eq!(
        current,
        json!({ "audit": { "level": "critical", "ignore": ["GHSA-aaaa-bbbb-cccc"] } }),
    );
}

#[test]
fn a_removed_section_keeps_only_the_env_members() {
    let mut current =
        json!({ "audit": { "level": "critical", "ignore": ["GHSA-aaaa-bbbb-cccc"] } });
    let environment = environment(json!({ "audit": { "level": "critical" } }));
    set_below_environment(&mut current, &environment, "audit".to_owned(), Value::Null);
    assert_eq!(current, json!({ "audit": { "level": "critical" } }));
}

#[test]
fn an_env_scalar_wins_over_a_config_dependency() {
    let mut current = json!({ "storeDir": "/from-env" });
    let environment = environment(json!({ "storeDir": "/from-env" }));
    set_below_environment(&mut current, &environment, "storeDir".to_owned(), json!("/dep"));
    assert_eq!(current, json!({ "storeDir": "/from-env" }));
}

#[test]
fn a_setting_the_env_leaves_unset_takes_the_config_dependency_value() {
    let mut current = json!({});
    set_below_environment(&mut current, &Map::new(), "storeDir".to_owned(), json!("/dep"));
    assert_eq!(current, json!({ "storeDir": "/dep" }));
}

#[test]
fn an_env_map_keeps_a_config_dependency_from_adding_entries() {
    let mut current = json!({ "allowBuilds": { "esbuild": true } });
    let environment = environment(json!({ "allowBuilds": { "esbuild": true } }));
    set_below_environment(
        &mut current,
        &environment,
        "allowBuilds".to_owned(),
        json!({ "esbuild": true, "postinstall-pkg": true }),
    );
    assert_eq!(current, json!({ "allowBuilds": { "esbuild": true } }));
}

#[test]
fn a_command_line_member_over_the_env_survives_a_config_dependency() {
    let mut current = json!({ "audit": { "level": "critical" } });
    let environment = environment(json!({ "audit": { "level": "high" } }));
    set_below_environment(
        &mut current,
        &environment,
        "audit".to_owned(),
        json!({ "level": "low", "ignore": ["GHSA-aaaa-bbbb-cccc"] }),
    );
    assert_eq!(
        current,
        json!({ "audit": { "level": "critical", "ignore": ["GHSA-aaaa-bbbb-cccc"] } }),
    );
}

#[test]
fn an_env_side_effects_cache_gate_keeps_a_config_dependency_exclude() {
    let mut current = json!({ "sideEffectsCache": { "write": false } });
    let environment = environment(json!({ "sideEffectsCache": { "write": false } }));
    set_below_environment(
        &mut current,
        &environment,
        "sideEffectsCache".to_owned(),
        json!({ "exclude": ["native-addon"] }),
    );
    assert_eq!(
        current,
        json!({ "sideEffectsCache": { "write": false, "exclude": ["native-addon"] } }),
    );
}
