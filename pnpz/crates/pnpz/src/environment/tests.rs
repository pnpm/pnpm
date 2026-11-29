use super::variables;
use crate::{
    lockfile::{
        LOCKFILE_VERSION,
        LockedPackage,
        LockedSystem,
        Lockfile,
        NixpkgsBuild,
        Scope,
    },
    manifest::{
        Group,
        MANIFEST_FILE_NAME,
        Manifest,
    },
};
use pnpz_nix_store::StorePath;
use pretty_assertions::assert_eq;
use std::fs;
use tempfile::TempDir;

const SYSTEM: &str = "x86_64-linux";
const HASH: &str = "1q8w6gl1ll0mwfkqc3c2yx005s6wwfrl";

fn package(group: Group, outputs: &[(&str, &str)]) -> LockedPackage {
    let outputs = outputs
        .iter()
        .map(|(output, name)| {
            let path = StorePath::from_base_name(&format!("{HASH}-{name}")).unwrap();
            ((*output).to_string(), path)
        })
        .collect();
    let build = NixpkgsBuild { nixpkgs: "0123abc".to_string(), attr: "attr".to_string(), outputs };
    let system = LockedSystem::Nixpkgs(build);
    LockedPackage {
        specifier: "latest".to_string(),
        version: "1.0.0".to_string(),
        group,
        systems: [(SYSTEM.to_string(), system)].into(),
    }
}

fn lockfile() -> Lockfile {
    let packages = [
        (
            "cacert",
            package(Group::Runtime, &[("out", "cacert"), ("unbundled", "cacert-unbundled")]),
        ),
        ("openssl", package(Group::Runtime, &[("bin", "openssl-bin"), ("man", "openssl-man")])),
        ("python3", package(Group::Development, &[("out", "python3")])),
    ];
    Lockfile {
        lockfile_version: LOCKFILE_VERSION,
        packages: packages
            .map(|(name, package)| (name.to_string(), package))
            .into(),
        closures: [].into(),
    }
}

fn manifest() -> Manifest {
    let temp = TempDir::new().unwrap();
    let text = "\
packages: [cacert, openssl]
devPackages: [python3]
env:
  LITERAL: as written
  OPENSSL: ${openssl}/bin/openssl
  PYTHON: ${python3}/bin/python3
  SSL_CERT_FILE: ${cacert}/etc/ssl/certs/ca-bundle.crt
";
    fs::write(temp.path().join(MANIFEST_FILE_NAME), text).unwrap();
    Manifest::load(temp.path()).unwrap()
}

fn rendered(system: &str, scope: Scope) -> Vec<(String, String)> {
    variables(&manifest(), &lockfile(), system, scope)
}

#[test]
fn replaces_a_placeholder_with_the_store_path_of_its_package() {
    let store = format!("/nix/store/{HASH}");
    let expected = [
        ("LITERAL", "as written".to_string()),
        ("OPENSSL", format!("{store}-openssl-bin/bin/openssl")),
        ("PYTHON", format!("{store}-python3/bin/python3")),
        ("SSL_CERT_FILE", format!("{store}-cacert/etc/ssl/certs/ca-bundle.crt")),
    ];
    assert_eq!(
        rendered(SYSTEM, Scope::Everything),
        expected.map(|(name, value)| (name.to_string(), value)),
    );
}

#[test]
fn leaves_out_a_variable_whose_package_is_not_installed() {
    let names = |variables: Vec<(String, String)>| -> Vec<String> {
        variables
            .into_iter()
            .map(|(name, _)| name)
            .collect()
    };
    assert_eq!(names(rendered(SYSTEM, Scope::Runtime)), ["LITERAL", "OPENSSL", "SSL_CERT_FILE"]);
    assert_eq!(names(rendered("aarch64-darwin", Scope::Everything)), ["LITERAL"]);
}
