use super::{
    wheel_resolution,
    wheel_targets,
};
use pnpm_lockfile::{
    LockfileResolution,
    PlatformAssetTarget,
    PypiResolution,
};
use pretty_assertions::assert_eq;

fn wheel(file_name: &str) -> PypiResolution {
    serde_json::from_value(serde_json::json!({
        "url": format!("https://files.example.test/{file_name}"),
        "integrity": "sha256-47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU=",
    }))
    .expect("a wheel")
}

fn target(os: &str, cpu: &str, libc: Option<&str>) -> PlatformAssetTarget {
    PlatformAssetTarget { os: os.to_string(), cpu: cpu.to_string(), libc: libc.map(str::to_string) }
}

#[test]
fn a_wheel_names_its_platforms_in_its_file_name() {
    let cases = [
        ("fake-1.0-py3-none-any.whl", vec![]),
        ("fake-1.0-cp313-cp313-win_amd64.whl", vec![target("win32", "x64", None)]),
        ("fake-1.0-cp313-cp313-win32.whl", vec![target("win32", "ia32", None)]),
        ("fake-1.0-cp313-cp313-macosx_11_0_arm64.whl", vec![target("darwin", "arm64", None)]),
        (
            "fake-1.0-cp313-cp313-macosx_10_13_universal2.whl",
            vec![target("darwin", "arm64", None), target("darwin", "x64", None)],
        ),
        (
            "fake-1.0-cp313-cp313-manylinux_2_17_x86_64.manylinux2014_x86_64.whl",
            vec![target("linux", "x64", None)],
        ),
        (
            "fake-1.0-cp313-cp313-musllinux_1_2_aarch64.whl",
            vec![target("linux", "arm64", Some("musl"))],
        ),
        ("fake-1.0-1-cp313-cp313-linux_armv7l.whl", vec![target("linux", "arm", None)]),
        ("fake-1.0-cp313-cp313-freebsd_14_0_amd64.whl", vec![]),
    ];
    for (file_name, targets) in cases {
        assert_eq!(wheel_targets(file_name), targets, "{file_name}");
    }
}

#[test]
fn one_wheel_for_every_platform_is_the_resolution() {
    let pure = wheel("fake-1.0-py3-none-any.whl");
    assert_eq!(
        wheel_resolution(vec![pure.clone(), pure.clone()]),
        Some(LockfileResolution::Pypi(pure)),
    );
    assert_eq!(wheel_resolution(Vec::new()), None);
}

#[test]
fn wheels_that_name_platforms_are_variants() {
    let linux = wheel("fake-1.0-cp313-cp313-manylinux_2_17_x86_64.whl");
    let windows = wheel("fake-1.0-cp313-cp313-win_amd64.whl");
    let pure = wheel("fake-1.0-py3-none-any.whl");
    let resolution =
        wheel_resolution(vec![pure.clone(), windows.clone(), linux.clone()]).expect("a resolution");
    let LockfileResolution::Variations(variations) = &resolution else {
        panic!("not variations: {resolution:?}");
    };
    let variants = variations.variants
        .iter()
        .map(|variant| (variant.resolution.clone(), variant.targets.clone()))
        .collect::<Vec<_>>();
    assert_eq!(
        variants,
        [
            (LockfileResolution::Pypi(linux.clone()), vec![target("linux", "x64", None)]),
            (LockfileResolution::Pypi(windows), vec![target("win32", "x64", None)]),
            (LockfileResolution::Pypi(pure), vec![]),
        ],
    );
    assert_eq!(resolution.pypi_wheels().map(|wheels| wheels.len()), Some(3));

    let alone = wheel_resolution(vec![linux]).expect("a resolution");
    assert!(matches!(alone, LockfileResolution::Variations(_)), "{alone:?}");
}
