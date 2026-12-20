use super::tags::is_tag_path;

#[test]
fn tag_paths_allow_namespaces_and_reject_dot_segments() {
    assert!(is_tag_path("tool/v1.2"));
    for tag in [".", "..", "tool/../v1.2", "tool/./v1.2", "tool//v1.2"] {
        assert!(!is_tag_path(tag), "{tag}");
    }
}
