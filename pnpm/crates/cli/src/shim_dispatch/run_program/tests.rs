use super::shebang_variables;
use pnpm_cmd_shim::EnvAssignment;

/// Windows takes the last value of the names that differ only by case.
#[test]
fn shebang_variables_keep_the_order_of_the_shebang() {
    let assignments = [("foo", "first"), ("FOO", "second")].map(|(name, value)| EnvAssignment {
        name: name.to_string(),
        value: value.to_string(),
    });
    let variables = shebang_variables(&assignments);
    assert_eq!(variables, [("foo", "first".into()), ("FOO", "second".into())]);
}
