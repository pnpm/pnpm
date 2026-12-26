use super::{
    copy_fixture,
    cyclonedx_component,
    pacquet,
    parse_sbom_output,
    run_sbom_json,
    run_sbom_json_from_store,
    spdx_package,
};
use std::{
    fs,
    path::Path,
};

const SPEC_VERSIONS: [&str; 3] = ["1.5", "1.6", "1.7"];

#[test]
fn sbom_cyclonedx_emits_non_spdx_licenses_as_names() {
    let tmp = copy_fixture("simple-sbom");
    set_root_license(tmp.path(), "BDS-3-Clause");
    set_dependency_license(tmp.path(), "UNLICENSED");

    for spec_version in SPEC_VERSIONS {
        let bom = cyclonedx_bom(tmp.path(), spec_version);

        assert_eq!(
            bom["metadata"]["component"]["licenses"],
            serde_json::json!([{ "license": { "name": "BDS-3-Clause" } }]),
        );
        assert_eq!(
            cyclonedx_component(&bom, "is-positive")["licenses"],
            serde_json::json!([{ "license": { "name": "UNLICENSED" } }]),
        );
    }
}

#[test]
fn sbom_cyclonedx_emits_spdx_identifiers_and_expressions() {
    let tmp = copy_fixture("simple-sbom");
    set_root_license(tmp.path(), "(MIT OR Apache-2.0)");
    set_dependency_license(tmp.path(), "mit");

    for spec_version in SPEC_VERSIONS {
        let bom = cyclonedx_bom(tmp.path(), spec_version);

        assert_eq!(
            bom["metadata"]["component"]["licenses"],
            serde_json::json!([{ "expression": "(MIT OR Apache-2.0)" }]),
        );
        assert_eq!(
            cyclonedx_component(&bom, "is-positive")["licenses"],
            serde_json::json!([{ "license": { "id": "MIT" } }]),
        );
    }
}

#[test]
fn sbom_spdx_declares_non_spdx_licenses_as_license_refs() {
    let tmp = copy_fixture("simple-sbom");
    set_root_license(tmp.path(), "Proprietary License");
    set_dependency_license(tmp.path(), "Proprietary-License");

    let document = run_sbom_json_from_store(tmp.path(), "spdx");

    let root = spdx_package(&document, "simple-sbom-test");
    assert_eq!(root["licenseDeclared"], "LicenseRef-Proprietary-License");
    assert_eq!(root["licenseConcluded"], "LicenseRef-Proprietary-License");
    let dependency = spdx_package(&document, "is-positive");
    assert_eq!(dependency["licenseDeclared"], "LicenseRef-Proprietary-License-2");
    assert_eq!(dependency["licenseConcluded"], "LicenseRef-Proprietary-License-2");
    assert_eq!(
        document["hasExtractedLicensingInfos"],
        serde_json::json!([
            {
                "licenseId": "LicenseRef-Proprietary-License",
                "name": "Proprietary License",
                "extractedText": "Proprietary License",
            },
            {
                "licenseId": "LicenseRef-Proprietary-License-2",
                "name": "Proprietary-License",
                "extractedText": "Proprietary-License",
            },
        ]),
    );
}

#[test]
fn sbom_spdx_emits_spdx_identifiers_and_expressions_verbatim() {
    let tmp = copy_fixture("simple-sbom");
    set_root_license(tmp.path(), "(MIT OR Apache-2.0)");
    set_dependency_license(tmp.path(), "mit");

    let document = run_sbom_json_from_store(tmp.path(), "spdx");

    assert_eq!(
        spdx_package(&document, "simple-sbom-test")["licenseDeclared"],
        "(MIT OR Apache-2.0)",
    );
    assert_eq!(spdx_package(&document, "is-positive")["licenseDeclared"], "MIT");
    assert!(document.get("hasExtractedLicensingInfos").is_none(), "{document:#}");
}

#[test]
fn sbom_spdx_declares_the_license_refs_an_expression_names() {
    let tmp = copy_fixture("simple-sbom");
    set_root_license(tmp.path(), "Acme");
    set_dependency_license(tmp.path(), "MIT OR LicenseRef-Acme");

    let document = run_sbom_json_from_store(tmp.path(), "spdx");

    assert_eq!(spdx_package(&document, "simple-sbom-test")["licenseDeclared"], "LicenseRef-Acme-2");
    assert_eq!(spdx_package(&document, "is-positive")["licenseDeclared"], "MIT OR LicenseRef-Acme");
    assert_eq!(
        document["hasExtractedLicensingInfos"],
        serde_json::json!([
            {
                "licenseId": "LicenseRef-Acme",
                "name": "LicenseRef-Acme",
                "extractedText": "LicenseRef-Acme",
            },
            { "licenseId": "LicenseRef-Acme-2", "name": "Acme", "extractedText": "Acme" },
        ]),
    );
}

#[test]
fn sbom_spdx_binds_a_license_ref_to_each_package_that_names_it() {
    let tmp = copy_fixture("simple-sbom");
    set_root_license(tmp.path(), "MIT OR LicenseRef-Custom");
    set_dependency_license(tmp.path(), "LicenseRef-Custom");

    let document = run_sbom_json_from_store(tmp.path(), "spdx");

    assert_eq!(
        spdx_package(&document, "simple-sbom-test")["licenseDeclared"],
        "MIT OR LicenseRef-Custom",
    );
    assert_eq!(spdx_package(&document, "is-positive")["licenseDeclared"], "LicenseRef-Custom-2");
    assert_eq!(
        document["hasExtractedLicensingInfos"],
        serde_json::json!([
            {
                "licenseId": "LicenseRef-Custom",
                "name": "LicenseRef-Custom",
                "extractedText": "LicenseRef-Custom",
            },
            {
                "licenseId": "LicenseRef-Custom-2",
                "name": "LicenseRef-Custom",
                "extractedText": "LicenseRef-Custom",
            },
        ]),
    );
}

#[test]
fn sbom_spdx_declares_an_expression_with_a_document_ref_as_free_text() {
    let tmp = copy_fixture("simple-sbom");
    let license = "MIT OR DocumentRef-other:LicenseRef-Acme";
    set_dependency_license(tmp.path(), license);

    let document = run_sbom_json_from_store(tmp.path(), "spdx");

    assert_eq!(
        spdx_package(&document, "is-positive")["licenseDeclared"],
        "LicenseRef-MIT-OR-DocumentRef-other-LicenseRef-Acme",
    );
    assert_eq!(document["hasExtractedLicensingInfos"][0]["extractedText"], license);
}

#[test]
fn sbom_spdx_declares_a_license_ref_without_a_suffix_as_free_text() {
    let tmp = copy_fixture("simple-sbom");

    for (license, expected) in [
        ("LicenseRef-", "LicenseRef-LicenseRef-"),
        ("MIT OR LicenseRef-", "LicenseRef-MIT-OR-LicenseRef-"),
    ] {
        set_dependency_license(tmp.path(), license);

        let document = run_sbom_json_from_store(tmp.path(), "spdx");

        assert_eq!(spdx_package(&document, "is-positive")["licenseDeclared"], expected);
        assert_eq!(
            document["hasExtractedLicensingInfos"],
            serde_json::json!([{ "licenseId": expected, "name": license, "extractedText": license }]),
        );
    }
}

#[test]
fn sbom_spdx_keeps_keywords_and_skips_blank_licenses() {
    let tmp = copy_fixture("simple-sbom");

    for (license, expected) in
        [("NONE", "NONE"), ("noassertion", "NOASSERTION"), (" \t", "NOASSERTION")]
    {
        set_dependency_license(tmp.path(), license);

        let document = run_sbom_json_from_store(tmp.path(), "spdx");

        let package = spdx_package(&document, "is-positive");
        assert_eq!(package["licenseDeclared"], expected, "license {license:?}");
        assert_eq!(package["licenseConcluded"], expected, "license {license:?}");
        assert!(document.get("hasExtractedLicensingInfos").is_none(), "{document:#}");
    }
}

#[test]
fn sbom_reads_the_legacy_license_fields_of_a_dependency() {
    let tmp = copy_fixture("simple-sbom");

    for (license_fields, cyclonedx_licenses, spdx_license) in [
        (
            serde_json::json!({ "licenses": [{ "type": "MIT", "url": "https://example.com/MIT" }] }),
            serde_json::json!([{ "license": { "id": "MIT" } }]),
            "MIT",
        ),
        (
            serde_json::json!({ "licenses": [{ "type": "MIT" }, { "type": "Apache-2.0" }] }),
            serde_json::json!([{ "expression": "(MIT OR Apache-2.0)" }]),
            "(MIT OR Apache-2.0)",
        ),
        (
            serde_json::json!({ "license": { "type": "ISC" } }),
            serde_json::json!([{ "license": { "id": "ISC" } }]),
            "ISC",
        ),
        (
            serde_json::json!({ "license": "", "licenses": [{ "type": "MIT" }] }),
            serde_json::json!([{ "license": { "id": "MIT" } }]),
            "MIT",
        ),
        (serde_json::json!({ "license": "" }), serde_json::Value::Null, "NOASSERTION"),
    ] {
        write_dependency_manifest(tmp.path(), &license_fields);

        let bom = cyclonedx_bom(tmp.path(), "1.6");
        assert_eq!(
            cyclonedx_component(&bom, "is-positive")["licenses"],
            cyclonedx_licenses,
            "license fields {license_fields}",
        );

        let document = run_sbom_json_from_store(tmp.path(), "spdx");
        let package = spdx_package(&document, "is-positive");
        assert_eq!(package["licenseDeclared"], spdx_license, "license fields {license_fields}");
        assert_eq!(package["licenseConcluded"], spdx_license, "license fields {license_fields}");
    }
}

#[test]
fn sbom_reads_the_legacy_licenses_list_of_a_linked_workspace_project() {
    let tmp = copy_fixture("workspace-sbom-populated");
    let manifest_path = tmp.path().join("shared-lib/package.json");
    let mut manifest: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(&manifest_path).expect("read the linked project manifest"),
    )
    .expect("parse the linked project manifest");
    manifest["licenses"] = serde_json::json!([{ "type": "MIT" }]);
    fs::write(manifest_path, manifest.to_string()).expect("write the linked project manifest");

    let app = tmp.path().join("app-a");
    let bom = run_sbom_json(&app, "cyclonedx", &[]);
    assert_eq!(
        cyclonedx_component(&bom, "shared-lib")["licenses"],
        serde_json::json!([{ "license": { "id": "MIT" } }]),
    );

    let document = run_sbom_json(&app, "spdx", &[]);
    let package = spdx_package(&document, "shared-lib");
    assert_eq!(package["licenseDeclared"], "MIT");
    assert_eq!(package["licenseConcluded"], "MIT");
}

#[test]
fn sbom_cyclonedx_gathers_license_texts_of_installed_packages() {
    let tmp = copy_fixture("simple-sbom");
    write_dependency_manifest(tmp.path(), &serde_json::json!({ "license": "MIT" }));
    let package_dir = dependency_package_dir(tmp.path());
    fs::write(package_dir.join("LICENSE"), "MIT License\n\nCopyright (c) 2024")
        .expect("write LICENSE");
    fs::write(package_dir.join("README.md"), "not a license").expect("write README.md");

    let bom = run_gathering_license_texts(tmp.path());

    let component = cyclonedx_component(&bom, "is-positive");
    assert_eq!(
        component["licenses"],
        serde_json::json!([{ "license": { "id": "MIT" } }]),
        "the declared license stays unchanged",
    );
    dbg!(&component["evidence"]["licenses"]);
    assert_eq!(
        component["evidence"]["licenses"],
        serde_json::json!([{
            "license": {
                "name": "LICENSE",
                "text": { "contentType": "text/plain", "content": "MIT License\n\nCopyright (c) 2024" }
            }
        }]),
    );
}

#[test]
fn sbom_cyclonedx_omits_license_evidence_without_the_flag() {
    let tmp = copy_fixture("simple-sbom");
    write_dependency_manifest(tmp.path(), &serde_json::json!({ "license": "MIT" }));
    fs::write(dependency_package_dir(tmp.path()).join("LICENSE"), "MIT License")
        .expect("write LICENSE");

    let bom = run_sbom_json_from_store(tmp.path(), "cyclonedx");
    assert!(
        cyclonedx_component(&bom, "is-positive").get("evidence").is_none(),
        "license texts are gathered only on request",
    );
}

#[test]
fn sbom_cyclonedx_gather_license_texts_with_lockfile_only_has_no_evidence() {
    let tmp = copy_fixture("simple-sbom");
    write_dependency_manifest(tmp.path(), &serde_json::json!({ "license": "MIT" }));
    fs::write(dependency_package_dir(tmp.path()).join("LICENSE"), "MIT License")
        .expect("write LICENSE");

    let bom = run_sbom_json(
        tmp.path(),
        "cyclonedx",
        &["--gather-license-texts", "--config.virtual-store-type=project"],
    );
    assert!(
        cyclonedx_component(&bom, "is-positive").get("evidence").is_none(),
        "--lockfile-only does not read package files",
    );
}

#[test]
fn sbom_cyclonedx_gathers_license_texts_of_linked_workspace_dependencies() {
    let tmp = copy_fixture("workspace-sbom-populated");
    fs::write(tmp.path().join("shared-lib/LICENSE"), "Workspace License Text")
        .expect("write workspace LICENSE");

    let app = tmp.path().join("app-a");
    let bom = parse_sbom_output(
        &pacquet(&app, ["sbom", "--sbom-format", "cyclonedx", "--gather-license-texts"])
            .output()
            .expect("run pacquet"),
    );

    assert_eq!(
        cyclonedx_component(&bom, "shared-lib")["evidence"]["licenses"],
        serde_json::json!([{
            "license": {
                "name": "LICENSE",
                "text": { "contentType": "text/plain", "content": "Workspace License Text" }
            }
        }]),
    );
}

#[test]
fn sbom_cyclonedx_gathers_no_license_text_from_a_copy_without_a_manifest() {
    let tmp = copy_fixture("simple-sbom");
    let package_dir = dependency_package_dir(tmp.path());
    fs::create_dir_all(&package_dir).expect("create the package directory");
    fs::write(package_dir.join("LICENSE"), "MIT License").expect("write LICENSE");

    let bom = run_gathering_license_texts(tmp.path());

    let component = cyclonedx_component(&bom, "is-positive");
    dbg!(component);
    assert!(component.get("evidence").is_none());
}

#[cfg(unix)]
#[test]
fn sbom_cyclonedx_gathers_no_license_text_through_a_slot_linked_outside_the_store() {
    let tmp = copy_fixture("simple-sbom");
    write_dependency_manifest(tmp.path(), &serde_json::json!({ "license": "MIT" }));
    fs::write(dependency_package_dir(tmp.path()).join("LICENSE"), "MIT License")
        .expect("write LICENSE");
    let slot = tmp.path().join("node_modules/.pnpm/is-positive@3.1.0");
    let outside = tmp.path().join("outside");
    fs::rename(&slot, &outside).expect("move the slot out of the store");
    std::os::unix::fs::symlink(&outside, &slot).expect("link the slot");

    let bom = run_gathering_license_texts(tmp.path());

    let component = cyclonedx_component(&bom, "is-positive");
    dbg!(component);
    assert!(component.get("evidence").is_none());
}

#[test]
fn sbom_gather_license_texts_requires_the_cyclonedx_format() {
    let tmp = copy_fixture("simple-sbom");
    let output = pacquet(tmp.path(), ["sbom", "--sbom-format", "spdx", "--gather-license-texts"])
        .output()
        .expect("run pacquet");
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains(
                "The --gather-license-texts option is only supported with --sbom-format cyclonedx.",
            ),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr),
    );
}

fn run_gathering_license_texts(workspace: &Path) -> serde_json::Value {
    let output = pacquet(
        workspace,
        [
            "sbom",
            "--sbom-format",
            "cyclonedx",
            "--gather-license-texts",
            "--config.virtual-store-type=project",
        ],
    )
    .output()
    .expect("run pacquet");
    parse_sbom_output(&output)
}

fn dependency_package_dir(workspace: &Path) -> std::path::PathBuf {
    workspace.join("node_modules/.pnpm/is-positive@3.1.0/node_modules/is-positive")
}

fn cyclonedx_bom(workspace: &Path, spec_version: &str) -> serde_json::Value {
    let output = pacquet(
        workspace,
        [
            "sbom",
            "--sbom-format",
            "cyclonedx",
            "--sbom-spec-version",
            spec_version,
            "--config.virtual-store-type=project",
        ],
    )
    .output()
    .expect("run pnpm sbom");
    parse_sbom_output(&output)
}

fn set_root_license(workspace: &Path, license: &str) {
    let manifest_path = workspace.join("package.json");
    let mut manifest: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&manifest_path).expect("read the root manifest"))
            .expect("parse the root manifest");
    manifest["license"] = serde_json::Value::String(license.to_string());
    fs::write(manifest_path, manifest.to_string()).expect("write the root manifest");
}

fn set_dependency_license(workspace: &Path, license: &str) {
    write_dependency_manifest(workspace, &serde_json::json!({ "license": license }));
}

/// Plants the installed copy of the fixture's only dependency, whose manifest
/// carries `license_fields` next to its name and version.
fn write_dependency_manifest(workspace: &Path, license_fields: &serde_json::Value) {
    let package_dir = dependency_package_dir(workspace);
    fs::create_dir_all(&package_dir).expect("create the package directory");
    let mut manifest = serde_json::json!({ "name": "is-positive", "version": "3.1.0" });
    manifest
        .as_object_mut()
        .expect("manifest object")
        .extend(
            license_fields
                .as_object()
                .expect("license fields object")
                .clone(),
        );
    fs::write(package_dir.join("package.json"), manifest.to_string())
        .expect("write the package manifest");
}
