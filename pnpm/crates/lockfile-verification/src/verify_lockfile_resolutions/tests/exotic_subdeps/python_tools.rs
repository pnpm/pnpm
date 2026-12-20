use super::{
    SilentReporter,
    VerifyError,
    VerifyLockfileResolutionsOptions,
    parse,
    verify_lockfile_resolutions,
};
use crate::ExoticSubdepsPolicy;

const WHEEL: &str = "{integrity: sha256-47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU=, type: pypi, url: https://files.example.test/fake-1.0-py3-none-any.whl}";

fn blocking() -> VerifyLockfileResolutionsOptions<'static> {
    VerifyLockfileResolutionsOptions {
        exotic_subdeps: ExoticSubdepsPolicy::block_unscoped(),
        ..Default::default()
    }
}

#[tokio::test]
async fn the_environment_of_a_python_tool_is_no_exotic_subdependency() {
    let lockfile = parse(&format!(
        "lockfileVersion: '9.0'

importers:

  .:
    devDependencies:
      fake-tool:
        specifier: pypi:fake-tool
        version: pypi:1.0

packages:

  fake-dep@pypi:2.0:
    resolution:
      type: variations
      variants:
        - resolution: {WHEEL}
          targets: []

  fake-tool@pypi:1.0:
    resolution: {WHEEL}
    engines: {{python: '3.13'}}
    hasBin: true

snapshots:

  fake-dep@pypi:2.0: {{}}

  fake-tool@pypi:1.0:
    dependencies:
      fake-dep: pypi:2.0
",
    ));
    verify_lockfile_resolutions::<SilentReporter>(&lockfile, &[], &blocking())
        .await
        .expect("a tool's environment passes");
}

#[tokio::test]
async fn a_python_distribution_under_a_registry_package_is_exotic() {
    let lockfile = parse(&format!(
        "lockfileVersion: '9.0'

importers:

  .:
    dependencies:
      reg-parent:
        specifier: 1.0.0
        version: 1.0.0

packages:

  reg-parent@1.0.0:
    resolution: {{integrity: sha512-TIE61hcgbI/SlJh/0c1sT1SZbBlpg7WiZcs65WPJhoIZQPhH1SCpcGA7LgrVXT15lwN3HV4GQM/MJ9aKEn3Qfg==}}

  fake-dep@pypi:2.0:
    resolution: {WHEEL}

snapshots:

  reg-parent@1.0.0:
    dependencies:
      fake-dep: pypi:2.0

  fake-dep@pypi:2.0: {{}}
",
    ));
    let error = verify_lockfile_resolutions::<SilentReporter>(&lockfile, &[], &blocking())
        .await
        .expect_err("a registry package cannot depend on a Python distribution");
    assert!(matches!(error, VerifyError::ExoticSubdep { .. }), "{error:?}");
}
