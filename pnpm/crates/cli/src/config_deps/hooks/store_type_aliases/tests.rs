use super::drop_cli_store_type;
use pnpm_config::Config;
use pretty_assertions::assert_eq;
use serde_json::{
    Value,
    json,
};

#[test]
fn a_cli_store_type_protects_both_spellings() {
    let config = Config {
        cli_settings: ["enableGlobalVirtualStore".to_string()].into(),
        ..Config::default()
    };
    let Value::Object(mut delta) = json!({"virtualStoreType": "project", "virtualStoreDir": "vs"})
    else {
        unreachable!()
    };
    drop_cli_store_type(&config, &mut delta);
    assert_eq!(Value::Object(delta), json!({"virtualStoreDir": "vs"}));
}

#[test]
fn a_hook_store_type_is_kept_when_the_cli_left_it_alone() {
    let Value::Object(mut delta) = json!({"virtualStoreType": "global"}) else { unreachable!() };
    drop_cli_store_type(&Config::default(), &mut delta);
    assert_eq!(Value::Object(delta), json!({"virtualStoreType": "global"}));
}
