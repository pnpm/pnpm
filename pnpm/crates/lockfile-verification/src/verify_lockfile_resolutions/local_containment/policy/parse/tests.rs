use pretty_assertions::assert_eq;

use super::extract_spec_local_path;

#[test]
fn extracts_the_local_path_an_npm_alias_wraps() {
    for (spec, path) in [
        ("npm:foo@file:../a@b", Some("../a@b")),
        ("npm:foo@link:../a@b", Some("../a@b")),
        ("npm:@scope/foo@file:../pkg@1.tgz", Some("../pkg@1.tgz")),
        ("npm:outer@npm:inner@link:../a@b", Some("../a@b")),
        ("npm:foo@git+file:///tmp/a@b/repo#main", Some("///tmp/a@b/repo")),
        ("npm:foo@workspace:bar@file:../a@b", Some("../a@b")),
        ("workspace:foo@file:../a@b", Some("../a@b")),
        ("workspace:../a@b", Some("../a@b")),
        ("npm:foo", None),
        ("npm:@scope/foo", None),
    ] {
        assert_eq!(extract_spec_local_path(spec), path, "extracting from {spec:?}");
    }
}
