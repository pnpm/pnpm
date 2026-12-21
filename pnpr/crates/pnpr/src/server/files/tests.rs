use super::is_mirrored_path;

#[test]
fn mirrored_paths_stay_below_the_upstream_base() {
    for path in [
        "index.json",
        "v22.0.0/node-v22.0.0-linux-x64.tar.xz",
        "v22.0.0/win-x64/node.lib",
        "20240107/cpython-3.12.1+20240107-x86_64-unknown-linux-gnu-install_only.tar.gz",
    ] {
        assert!(is_mirrored_path(path), "{path}");
    }
    for path in [
        "",
        "v22.0.0/",
        "../index.json",
        "v22.0.0/../../secret",
        ".well-known/x",
        "v22.0.0//node.lib",
        "v22.0.0/node%2Elib",
        "index.json?x=1",
        r"a\b",
    ] {
        assert!(!is_mirrored_path(path), "{path}");
    }
}
