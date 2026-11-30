use super::{
    LOCKFILE_NAME,
    LockedPackage,
    LockedPath,
    LockedSystem,
    Lockfile,
    LockfileError,
    NixpkgsBuild,
    Scope,
    UnpackedArchive,
};
use crate::{
    archive::Archive,
    manifest::Group,
};
use pnpz_nix_store::{
    NarHash,
    StorePath,
};
use pretty_assertions::assert_eq;
use std::fs;
use tempfile::TempDir;
use text_block_macros::text_block_fnl;

const HELLO: &str = "/nix/store/1q8w6gl1ll0mwfkqc3c2yx005s6wwfrl-hello-2.12.1";
const GLIBC: &str = "/nix/store/h4wfwic161kxrr74jlzla5lsm28hgary-glibc-2.44-25";

fn lockfile() -> Lockfile {
    let path = |text: &str| StorePath::from_absolute(text).unwrap();
    let locked = |references: &[&str]| LockedPath {
        nar_hash: NarHash::parse("sha256-47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU=").unwrap(),
        nar_size: 120,
        references: references
            .iter()
            .map(|text| StorePath::from_absolute(text))
            .map(Result::unwrap)
            .collect(),
    };
    let system = LockedSystem::Nixpkgs(NixpkgsBuild {
        nixpkgs: "55ba7f49ef2962b42cbd126522b7df5f95037679".to_string(),
        attr: "hello".to_string(),
        outputs: [("out".to_string(), path(HELLO))].into(),
    });
    let package = LockedPackage {
        specifier: "latest".to_string(),
        version: "2.12.1".to_string(),
        group: Group::Runtime,
        systems: [("x86_64-linux".to_string(), system)].into(),
    };
    let closure = [(path(HELLO), locked(&[GLIBC, HELLO])), (path(GLIBC), locked(&[]))].into();
    Lockfile {
        lockfile_version: 1,
        packages: [("hello".to_string(), package)].into(),
        closures: [("x86_64-linux".to_string(), closure)].into(),
    }
}

#[test]
fn writes_the_documented_format() {
    let temp = TempDir::new().unwrap();
    lockfile().save(temp.path()).unwrap();
    let text = fs::read_to_string(temp.path().join(LOCKFILE_NAME)).unwrap();
    assert_eq!(
        text,
        text_block_fnl! {
            "{"
            r#"	"lockfileVersion": 1,"#
            ""
            r#"	"packages": {"#
            r#"		"hello": {"#
            r#"			"specifier": "latest","#
            r#"			"version": "2.12.1","#
            r#"			"systems": {"#
            r#"				"x86_64-linux": {"#
            r#"					"nixpkgs": "55ba7f49ef2962b42cbd126522b7df5f95037679","#
            r#"					"attr": "hello","#
            r#"					"outputs": {"#
            r#"						"out": "/nix/store/1q8w6gl1ll0mwfkqc3c2yx005s6wwfrl-hello-2.12.1","#
            "					},"
            "				},"
            "			},"
            "		},"
            "	},"
            ""
            r#"	"closures": {"#
            r#"		"x86_64-linux": {"#
            r#"			"/nix/store/1q8w6gl1ll0mwfkqc3c2yx005s6wwfrl-hello-2.12.1": {"#
            r#"				"narHash": "sha256-47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU=","#
            r#"				"narSize": 120,"#
            r#"				"references": ["#
            r#"					"/nix/store/h4wfwic161kxrr74jlzla5lsm28hgary-glibc-2.44-25","#
            r#"					"/nix/store/1q8w6gl1ll0mwfkqc3c2yx005s6wwfrl-hello-2.12.1","#
            "				],"
            "			},"
            r#"			"/nix/store/h4wfwic161kxrr74jlzla5lsm28hgary-glibc-2.44-25": {"#
            r#"				"narHash": "sha256-47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU=","#
            r#"				"narSize": 120,"#
            "			},"
            "		},"
            "	},"
            "}"
        },
    );
    assert_eq!(Lockfile::load(temp.path()).unwrap(), Some(lockfile()));
}

/// The file keeps its `.yaml` name because a YAML reader parses it as the
/// same document.
#[test]
fn a_yaml_reader_parses_the_file_as_the_same_document() {
    let temp = TempDir::new().unwrap();
    lockfile().save(temp.path()).unwrap();
    let text = fs::read_to_string(temp.path().join(LOCKFILE_NAME)).unwrap();
    assert_eq!(yaml_serde::from_str::<Lockfile>(&text).unwrap(), lockfile());
}

#[test]
fn rejects_a_block_style_yaml_document() {
    let temp = TempDir::new().unwrap();
    fs::write(temp.path().join(LOCKFILE_NAME), "lockfileVersion: 1\npackages: {}\nclosures: {}\n")
        .unwrap();
    let error = Lockfile::load(temp.path()).unwrap_err();
    assert!(matches!(error, LockfileError::Invalid { .. }), "{error}");
}

#[test]
fn a_missing_lockfile_is_none() {
    let temp = TempDir::new().unwrap();
    assert_eq!(Lockfile::load(temp.path()).unwrap(), None);
}

#[test]
fn rejects_a_store_path_outside_the_store() {
    let temp = TempDir::new().unwrap();
    lockfile().save(temp.path()).unwrap();
    let path = temp.path().join(LOCKFILE_NAME);
    let text =
        fs::read_to_string(&path).unwrap().replace(r#""out": "/nix/store/"#, r#""out": "/usr/"#);
    fs::write(&path, text).unwrap();
    let error = Lockfile::load(temp.path()).unwrap_err();
    assert!(matches!(error, LockfileError::Invalid { .. }), "{error}");
}

#[test]
fn rejects_another_lockfile_version() {
    let temp = TempDir::new().unwrap();
    let mut newer = lockfile();
    newer.lockfile_version = 2;
    newer.save(temp.path()).unwrap();
    let error = Lockfile::load(temp.path()).unwrap_err();
    assert!(matches!(error, LockfileError::UnsupportedVersion { found: 2, .. }), "{error}");
}

#[test]
fn lists_the_environment_of_a_system() {
    let lockfile = lockfile();
    let paths: Vec<String> = lockfile
        .environment_paths("x86_64-linux", Scope::Everything)
        .into_iter()
        .map(ToString::to_string)
        .collect();
    assert_eq!(paths, [HELLO]);
    assert_eq!(
        lockfile.environment_paths("aarch64-darwin", Scope::Everything),
        Vec::<&StorePath>::new(),
    );
}

#[test]
fn a_development_package_is_marked_and_left_out_of_the_runtime_scope() {
    let temp = TempDir::new().unwrap();
    let mut lockfile = lockfile();
    lockfile.packages.get_mut("hello").unwrap().group = Group::Development;
    lockfile.save(temp.path()).unwrap();

    let text = fs::read_to_string(temp.path().join(LOCKFILE_NAME)).unwrap();
    let marked =
        "\t\t\t\"version\": \"2.12.1\",\n\t\t\t\"group\": \"development\",\n\t\t\t\"systems\": {\n";
    assert!(text.contains(marked), "{text}");
    assert_eq!(Lockfile::load(temp.path()).unwrap(), Some(lockfile.clone()));
    assert_eq!(lockfile.environment_paths("x86_64-linux", Scope::Everything).len(), 1);
    assert_eq!(
        lockfile.environment_paths("x86_64-linux", Scope::Runtime),
        Vec::<&StorePath>::new(),
    );
}

#[test]
fn records_the_archive_a_build_was_unpacked_from() {
    const TOOL: &str = "/nix/store/vmk4kwr29h48zjlk1kqgnxhnam4r9afq-tool-1.2.3";
    let temp = TempDir::new().unwrap();
    let tool = StorePath::from_absolute(TOOL).unwrap();
    let archive = Archive {
        url: "https://example.com/tool-1.2.3.tar.gz".to_string(),
        sha256: "ab".repeat(32).try_into().unwrap(),
    };
    let build = UnpackedArchive {
        archive: archive.clone(),
        outputs: [("out".to_string(), tool.clone())].into(),
    };
    let mut lockfile = lockfile();
    let hello = lockfile.packages["hello"].clone();
    let package = LockedPackage {
        specifier: "1.2.3".to_string(),
        version: "1.2.3".to_string(),
        systems: [("x86_64-linux".to_string(), LockedSystem::Archive(build))].into(),
        ..hello
    };
    lockfile.packages.insert("tool".to_string(), package);
    lockfile.save(temp.path()).unwrap();

    let text = fs::read_to_string(temp.path().join(LOCKFILE_NAME)).unwrap();
    let expected = [
        r#"		"tool": {"#.to_string(),
        r#"			"specifier": "1.2.3","#.to_string(),
        r#"			"version": "1.2.3","#.to_string(),
        r#"			"systems": {"#.to_string(),
        r#"				"x86_64-linux": {"#.to_string(),
        r#"					"archive": {"#.to_string(),
        r#"						"url": "https://example.com/tool-1.2.3.tar.gz","#.to_string(),
        format!(r#"						"sha256": "{}","#, "ab".repeat(32)),
        "					},".to_string(),
        r#"					"outputs": {"#.to_string(),
        format!(r#"						"out": "{TOOL}","#),
        "					},".to_string(),
    ]
    .join("\n");
    assert!(text.contains(&expected), "{text}");
    assert_eq!(Lockfile::load(temp.path()).unwrap(), Some(lockfile.clone()));
    assert_eq!(lockfile.archives("x86_64-linux"), [(&tool, &archive)].into());
    assert_eq!(lockfile.archives("aarch64-linux"), [].into());
}
