use super::{
    SbomComponent,
    SbomComponentType,
    SbomResult,
    license::{
        LicenseKind,
        license_kind,
    },
    metadata::{
        base64_to_hex,
        build_purl,
        generate_uuid_v4,
    },
    tools::PlatformDownload,
};
use std::collections::{
    HashMap,
    HashSet,
};

pub(super) fn sanitize_spdx_id(value: &str) -> String {
    value
        .chars()
        .map(|ch| if ch.is_ascii_alphanumeric() || ch == '.' || ch == '-' { ch } else { '-' })
        .collect()
}

pub(super) fn serialize_spdx(result: &SbomResult, compact: bool) -> String {
    let root_purl = build_purl(&result.root_name, &result.root_version);
    let root_spdx_id = "SPDXRef-RootPackage";
    let mut licenses = ExtractedLicenses::declaring_refs_of(
        std::iter::once(result.root_license.as_deref())
            .chain(result.components.iter().map(|component| component.license.as_deref())),
    );
    let (spdx_packages, spdx_id_map) =
        spdx_packages(result, &mut licenses, &root_purl, root_spdx_id);
    let spdx_relationships = spdx_relationships(result, root_spdx_id, &spdx_id_map);

    let mut doc = serde_json::json!({
        "spdxVersion": "SPDX-2.3",
        "dataLicense": "CC0-1.0",
        "SPDXID": "SPDXRef-DOCUMENT",
        "name": result.root_name,
        "documentNamespace": spdx_document_namespace(result),
        "creationInfo": {
            "created": pnpm_time::format_seconds(jiff::Timestamp::now()),
            "creators": ["Tool: pnpm"],
        },
        "packages": spdx_packages,
        "relationships": spdx_relationships,
    });
    if !licenses.infos.is_empty() {
        doc["hasExtractedLicensingInfos"] = serde_json::Value::Array(licenses.infos);
    }

    if compact {
        serde_json::to_string(&doc).expect("JSON serialization")
    } else {
        serde_json::to_string_pretty(&doc).expect("JSON serialization")
    }
}

/// The root package followed by one package per component, and the SPDX id
/// each component reference was given.
fn spdx_packages<'a>(
    result: &'a SbomResult,
    licenses: &mut ExtractedLicenses,
    root_purl: &'a str,
    root_spdx_id: &str,
) -> (Vec<serde_json::Value>, HashMap<&'a str, String>) {
    let root_purpose = match result.root_type {
        SbomComponentType::Library => "LIBRARY",
        SbomComponentType::Application => "APPLICATION",
    };
    let mut spdx_id_map: HashMap<&str, String> = HashMap::new();
    spdx_id_map.insert(root_purl, root_spdx_id.to_string());
    let root_license = licenses.license_value(0, result.root_license.as_deref());
    let mut spdx_packages =
        vec![spdx_root_package(result, &root_license, root_purl, root_spdx_id, root_purpose)];
    for (index, component) in result.components.iter().enumerate() {
        let spdx_id = format!(
            "SPDXRef-Package-{}-{}-{index}",
            sanitize_spdx_id(&component.name),
            sanitize_spdx_id(&component.version),
        );
        spdx_id_map.insert(component.bom_ref.as_str(), spdx_id.clone());
        let license = licenses.license_value(index + 1, component.license.as_deref());
        spdx_packages.push(spdx_component_package(component, &license, &spdx_id));
    }
    (spdx_packages, spdx_id_map)
}

/// The document's relationships: it describes the root package, and each
/// dependency edge between packages it lists, deduplicated.
fn spdx_relationships(
    result: &SbomResult,
    root_spdx_id: &str,
    spdx_id_map: &HashMap<&str, String>,
) -> Vec<serde_json::Value> {
    let mut relationships: Vec<serde_json::Value> = vec![serde_json::json!({
        "spdxElementId": "SPDXRef-DOCUMENT",
        "relatedSpdxElement": root_spdx_id,
        "relationshipType": "DESCRIBES",
    })];
    let mut seen_rels: HashSet<(&str, &str)> = HashSet::new();
    for relationship in &result.relationships {
        let (Some(from_id), Some(to_id)) = (
            spdx_id_map.get(relationship.from.as_str()),
            spdx_id_map.get(relationship.to.as_str()),
        ) else {
            continue;
        };
        if !seen_rels.insert((from_id.as_str(), to_id.as_str())) {
            continue;
        }
        relationships.push(serde_json::json!({
            "spdxElementId": from_id,
            "relatedSpdxElement": to_id,
            "relationshipType": "DEPENDS_ON",
        }));
    }
    relationships
}

/// The `LicenseRef-` identifiers a document uses, and the
/// `hasExtractedLicensingInfos` entries that declare them: the references
/// that manifest expressions name, and the ones generated for license values
/// that are not SPDX identifiers or expressions.
///
/// A package is addressed by its position in the document: the root is `0`,
/// and the component at index `i` is `i + 1`.
#[derive(Default)]
struct ExtractedLicenses {
    ids_by_name: HashMap<String, String>,
    ref_ids: HashMap<(usize, String), String>,
    used_ids: HashSet<String>,
    infos: Vec<serde_json::Value>,
}

impl ExtractedLicenses {
    /// Declares every `LicenseRef-` that an expression among `licenses` names,
    /// before any id is generated, so a generated id never takes one of them.
    ///
    /// The document has no text for such a license, so its declaration carries
    /// the reference itself. Manifests by different authors may use one label
    /// for different terms, so each package gets its own binding: the first
    /// package to name a reference keeps it, and a later one's is renamed.
    fn declaring_refs_of<'a>(licenses: impl IntoIterator<Item = Option<&'a str>>) -> Self {
        let refs_by_package: Vec<Vec<&str>> = licenses
            .into_iter()
            .map(|license| license.and_then(expression_license_refs).unwrap_or_default())
            .collect();
        let mut extracted = Self {
            used_ids: refs_by_package
                .iter()
                .flatten()
                .map(ToString::to_string)
                .collect(),
            ..Self::default()
        };
        let mut owned_refs: HashSet<&str> = HashSet::new();
        for (package, license_refs) in refs_by_package.iter().enumerate() {
            for &license_ref in license_refs {
                let key = (package, license_ref.to_string());
                if extracted.ref_ids.contains_key(&key) {
                    continue;
                }
                let id = if owned_refs.insert(license_ref) {
                    license_ref.to_string()
                } else {
                    extracted.unused_id(license_ref)
                };
                extracted.declare(&id, license_ref);
                extracted.ref_ids.insert(key, id);
            }
        }
        extracted
    }

    /// The `licenseDeclared` and `licenseConcluded` value for the `license` of
    /// the package at position `package`.
    ///
    /// An expression that names a `DocumentRef-` is declared as free text: the
    /// SBOM has no external document for the reference to point to.
    fn license_value(&mut self, package: usize, license: Option<&str>) -> String {
        let Some(license) = license.filter(|license| !license.trim().is_empty()) else {
            return "NOASSERTION".to_string();
        };
        if let Some(keyword) = spdx_keyword(license) {
            return keyword.to_string();
        }
        match license_kind(license) {
            LicenseKind::Id(id) => id.to_string(),
            LicenseKind::Expression(expression) if local_license_refs(expression).is_some() => {
                self.rename_license_refs(package, expression.trim_matches(' '))
            }
            LicenseKind::Expression(name) | LicenseKind::Name(name) => self.license_ref(name),
        }
    }

    /// `expression` with each `LicenseRef-` replaced by the id
    /// [`Self::declaring_refs_of`] bound it to for `package`.
    fn rename_license_refs(&self, package: usize, expression: &str) -> String {
        let mut renamed = String::with_capacity(expression.len());
        let mut token_start = 0;
        for (index, ch) in expression.char_indices() {
            if matches!(ch, ' ' | '(' | ')') {
                renamed.push_str(self.ref_id(package, &expression[token_start..index]));
                renamed.push(ch);
                token_start = index + ch.len_utf8();
            }
        }
        renamed.push_str(self.ref_id(package, &expression[token_start..]));
        renamed
    }

    fn ref_id<'a>(&'a self, package: usize, token: &'a str) -> &'a str {
        self.ref_ids
            .get(&(package, token.to_string()))
            .map_or(token, String::as_str)
    }

    /// Two names that sanitize to the same identifier get a numeric suffix,
    /// so each `LicenseRef-` still names one text.
    fn license_ref(&mut self, name: &str) -> String {
        if let Some(id) = self.ids_by_name.get(name) {
            return id.clone();
        }
        let trimmed = name.trim();
        let suffix = trimmed
            .strip_prefix("LicenseRef-")
            .filter(|suffix| !suffix.is_empty())
            .unwrap_or(trimmed);
        let id = self.unused_id(&format!("LicenseRef-{}", sanitize_spdx_id(suffix)));
        self.declare(&id, name);
        self.ids_by_name.insert(name.to_string(), id.clone());
        id
    }

    /// `base`, or `base` with the lowest numeric suffix no id in the document
    /// has.
    fn unused_id(&self, base: &str) -> String {
        if !self.used_ids.contains(base) {
            return base.to_string();
        }
        let mut count = 2;
        let mut id = format!("{base}-2");
        while self.used_ids.contains(&id) {
            count += 1;
            id = format!("{base}-{count}");
        }
        id
    }

    fn declare(&mut self, id: &str, text: &str) {
        self.used_ids.insert(id.to_string());
        self.infos.push(serde_json::json!({
            "licenseId": id,
            "name": text,
            "extractedText": text,
        }));
    }
}

fn expression_license_refs(license: &str) -> Option<Vec<&str>> {
    match license_kind(license) {
        LicenseKind::Expression(expression) => local_license_refs(expression),
        LicenseKind::Id(_) | LicenseKind::Name(_) => None,
    }
}

/// The `LicenseRef-` identifiers `expression` names, or `None` when it names
/// one this document cannot declare: a `DocumentRef-` into another document,
/// a reference whose prefix is not cased as SPDX writes it, or one with an
/// empty suffix.
fn local_license_refs(expression: &str) -> Option<Vec<&str>> {
    let mut license_refs = Vec::new();
    for token in expression
        .split([' ', '(', ')'])
        .filter(|token| !token.is_empty())
    {
        let lowercase = token.to_ascii_lowercase();
        if lowercase.starts_with("documentref-") {
            return None;
        }
        if token
            .strip_prefix("LicenseRef-")
            .is_some_and(|suffix| !suffix.is_empty())
        {
            license_refs.push(token);
        } else if lowercase.starts_with("licenseref-") {
            return None;
        }
    }
    Some(license_refs)
}

/// `NONE` or `NOASSERTION`, which SPDX accepts as a whole license field.
fn spdx_keyword(license: &str) -> Option<&'static str> {
    ["NONE", "NOASSERTION"]
        .into_iter()
        .find(|keyword| license.trim().eq_ignore_ascii_case(keyword))
}

/// One installed package as an SPDX package.
fn spdx_component_package(
    component: &SbomComponent,
    comp_license: &str,
    spdx_id: &str,
) -> serde_json::Value {
    let download_loc = component.tarball_url.as_deref().unwrap_or("NOASSERTION");
    let mut pkg = serde_json::json!({
        "SPDXID": spdx_id,
        "name": component.name,
        "versionInfo": component.version,
        "downloadLocation": download_loc,
        "filesAnalyzed": false,
        "licenseConcluded": comp_license,
        "licenseDeclared": comp_license,
        "copyrightText": "NOASSERTION",
        "externalRefs": [{
            "referenceCategory": "PACKAGE-MANAGER",
            "referenceType": "purl",
            "referenceLocator": component.purl,
        }],
    });
    if let Some(description) = &component.description {
        pkg["description"] = serde_json::Value::String(description.clone());
    }
    if let Some(homepage) = &component.homepage {
        pkg["homepage"] = serde_json::Value::String(homepage.clone());
    }
    if let Some(author) = &component.author {
        pkg["supplier"] = serde_json::Value::String(format!("Person: {author}"));
    }
    if let Some(integrity) = &component.integrity
        && let Some(checksums) = integrity_to_spdx_checksums(integrity)
    {
        pkg["checksums"] = serde_json::Value::Array(checksums);
    }
    if !component.platform_downloads.is_empty() {
        pkg["sourceInfo"] = serde_json::Value::String(source_info(&component.platform_downloads));
    }
    pkg
}

/// The download of every platform. `downloadLocation` holds one address, so a
/// package with several has them here.
fn source_info(downloads: &[PlatformDownload]) -> String {
    let lines: Vec<String> = downloads
        .iter()
        .map(|download| format!("{}: {}", download.platforms, download.url))
        .collect();
    lines.join("\n")
}

/// The SPDX package describing the project the SBOM is for.
fn spdx_root_package(
    result: &SbomResult,
    license_value: &str,
    root_purl: &str,
    root_spdx_id: &str,
    root_purpose: &str,
) -> serde_json::Value {
    let mut root_package = serde_json::json!({
        "SPDXID": root_spdx_id,
        "name": result.root_name,
        "versionInfo": result.root_version,
        "downloadLocation": "NOASSERTION",
        "filesAnalyzed": false,
        "primaryPackagePurpose": root_purpose,
        "licenseConcluded": license_value,
        "licenseDeclared": license_value,
        "copyrightText": "NOASSERTION",
        "externalRefs": [{
            "referenceCategory": "PACKAGE-MANAGER",
            "referenceType": "purl",
            "referenceLocator": root_purl,
        }],
    });
    if let Some(description) = &result.root_description {
        root_package["description"] = serde_json::Value::String(description.clone());
    }
    if let Some(author) = &result.root_author {
        root_package["supplier"] = serde_json::Value::String(format!("Person: {author}"));
    }
    if let Some(repository) = &result.root_repository {
        root_package["homepage"] = serde_json::Value::String(repository.clone());
    }
    root_package
}

fn integrity_to_spdx_checksums(integrity: &str) -> Option<Vec<serde_json::Value>> {
    let mut checksums = Vec::new();
    for part in integrity.split_whitespace() {
        let Some((alg, hash)) = part.split_once('-') else { continue };
        let spdx_alg = match alg {
            "sha1" => "SHA1",
            "sha256" => "SHA256",
            "sha384" => "SHA384",
            "sha512" => "SHA512",
            "md5" => "MD5",
            _ => continue,
        };
        let hex = base64_to_hex(hash)?;
        checksums.push(serde_json::json!({
            "algorithm": spdx_alg,
            "checksumValue": hex,
        }));
    }
    if checksums.is_empty() { None } else { Some(checksums) }
}

fn spdx_document_namespace(result: &SbomResult) -> String {
    format!(
        "https://spdx.org/spdxdocs/{}-{}-{}",
        sanitize_spdx_id(&result.root_name),
        result.root_version,
        generate_uuid_v4(),
    )
}
