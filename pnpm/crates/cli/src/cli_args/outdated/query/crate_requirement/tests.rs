use super::minimum_of_crate_requirement;

#[test]
fn the_minimum_follows_cargo_requirement_rules() {
    for (requirement, minimum) in [
        ("1.2.3", Some("1.2.3")),
        ("1.2", Some("1.2.0")),
        ("^1.0.0", Some("1.0.0")),
        ("~1.4", Some("1.4.0")),
        ("1.0.0, >=1.2.0", Some("1.2.0")),
        (">=1.0.0, <2.0.0", Some("1.0.0")),
        (">1.0.0", Some("1.0.1")),
        (">1.2", Some("1.3.0")),
        ("^2.0.0-rc.1", Some("2.0.0-rc.1")),
        ("<2.0.0", None),
        ("not a requirement", None),
    ] {
        assert_eq!(
            minimum_of_crate_requirement(requirement).map(|version| version.to_string()),
            minimum.map(str::to_string),
            "{requirement}",
        );
    }
}
