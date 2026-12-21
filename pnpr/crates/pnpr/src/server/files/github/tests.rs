use super::{
    api_request,
    raw_request,
};

#[test]
fn api_requests_are_the_release_reads_pnpm_makes() {
    for (path, query, request) in [
        (
            "repos/acme/tool/releases",
            Some("per_page=100&page=2"),
            "repos/acme/tool/releases?per_page=100&page=2",
        ),
        (
            "repos/acme/tool/tags",
            Some("page=2&per_page=100"),
            "repos/acme/tool/tags?per_page=100&page=2",
        ),
        ("repos/acme/tool/releases", None, "repos/acme/tool/releases"),
        ("repos/acme/tool/releases/tags/v1.0.0", None, "repos/acme/tool/releases/tags/v1.0.0"),
        (
            "repos/acme/tool/releases/tags/cli/v1.0.0",
            None,
            "repos/acme/tool/releases/tags/cli/v1.0.0",
        ),
        ("repos/acme/tool/git/ref/tags/v1.0.0", None, "repos/acme/tool/git/ref/tags/v1.0.0"),
    ] {
        assert_eq!(api_request(path, query).as_deref(), Some(request), "{path}");
    }
    for (path, query) in [
        ("repos/acme/tool/releases", Some("per_page=100&sort=x")),
        ("repos/acme/tool/releases", Some("page=-1")),
        ("repos/acme/tool/releases", Some("page=99999999")),
        ("repos/acme/tool/releases/tags", None),
        ("repos/acme/tool/issues", None),
        ("user", None),
        ("repos/acme/tool/releases/assets/1", None),
    ] {
        assert_eq!(api_request(path, query), None, "{path}");
    }
}

#[test]
fn raw_files_read_the_contents_api_at_one_ref() {
    assert_eq!(
        raw_request("aquaproj/aqua-registry/raw/v4.300.0/pkgs/cli/cli/registry.yaml").as_deref(),
        Some("repos/aquaproj/aqua-registry/contents/pkgs/cli/cli/registry.yaml?ref=v4.300.0"),
    );
    assert_eq!(
        raw_request("acme/tool/raw/v1.0.0+build/.github/workflows/build.yml").as_deref(),
        Some("repos/acme/tool/contents/.github/workflows/build.yml?ref=v1.0.0%2Bbuild"),
    );
    assert_eq!(
        raw_request("acme/tool/raw/main/docs/café notes.md").as_deref(),
        Some("repos/acme/tool/contents/docs/caf%C3%A9%20notes.md?ref=main"),
    );
    for path in [
        "aquaproj/aqua-registry/blob/v4/x.yaml",
        "aquaproj/aqua-registry/raw/v4",
        "acme/tool/raw/main/../secret",
        "acme/tool/raw/main/a//b",
        "acme/tool/raw/../x.yaml",
    ] {
        assert_eq!(raw_request(path), None, "{path}");
    }
}
