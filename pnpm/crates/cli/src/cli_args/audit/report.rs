//! The registry audit response, and the report shape derived from it.

use super::{
    AuditIndexRequest,
    AuditPathIndex,
    Include,
    PathInfo,
    build_audit_path_index,
    infer_patched_versions,
    lockfile_to_audit_request,
    satisfies_safe,
    severity::AdvisorySeverity,
};
use derive_more::{
    Display,
    Error,
};
use miette::Diagnostic;
use pnpm_lockfile::{
    EnvLockfile,
    Lockfile,
};
use serde::{
    Deserialize,
    Serialize,
};
use std::collections::{
    BTreeMap,
    HashMap,
    HashSet,
};

#[derive(Debug, Display, Error, Diagnostic)]
#[non_exhaustive]
pub(crate) enum AuditError {
    #[display("No pnpm-lock.yaml found: Cannot audit a project without a lockfile")]
    #[diagnostic(code(ERR_PNPM_AUDIT_NO_LOCKFILE))]
    NoLockfile,

    #[display(
        r#"pnpm-lock.yaml has no entry for these selected workspace projects: {importer_ids}. Run "pnpm install" to update it."#
    )]
    #[diagnostic(code(ERR_PNPM_AUDIT_MISSING_IMPORTERS))]
    MissingImporters { importer_ids: String },

    #[display("No installed packages found to audit")]
    #[diagnostic(code(ERR_PNPM_AUDIT_NO_PACKAGES))]
    NoPackages,

    #[display(
        "Cannot audit signatures of package \"{package_key}\": its registry prefix '{registry_name}:' is not declared by the registries setting."
    )]
    #[diagnostic(
        code(ERR_PNPM_MISSING_NAMED_REGISTRY),
        help("Add a registries entry with \"prefix: {registry_name}\" to pnpm-workspace.yaml.")
    )]
    MissingNamedRegistry { package_key: String, registry_name: String },

    #[display("No pnpm-lock.yaml found after update: Cannot report fixed vulnerabilities")]
    #[diagnostic(code(ERR_PNPM_AUDIT_NO_LOCKFILE))]
    NoLockfileAfterUpdate,

    #[display("Unknown audit subcommand: {subcommand}")]
    #[diagnostic(code(ERR_PNPM_AUDIT_UNKNOWN_SUBCOMMAND))]
    UnknownSubcommand { subcommand: String },

    #[display("Invalid value for --fix: {value}. Should be one of \"override\" or \"update\"")]
    #[diagnostic(code(ERR_PNPM_INVALID_FIX_OPTION))]
    InvalidFixOption { value: String },

    /// A fix flow writes no ignores, so the ignore flag would be dropped.
    #[display(r#""{fix_flag}" may not be used with "{ignore_flag}""#)]
    #[diagnostic(code(ERR_PNPM_AUDIT_FIX_WITH_IGNORE))]
    FixWithIgnore { fix_flag: &'static str, ignore_flag: &'static str },

    #[display(
        "Cannot ignore advisory {id} ({module_name}): the registry did not provide a GHSA id or a resolvable url."
    )]
    #[diagnostic(code(ERR_PNPM_AUDIT_MISSING_GHSA))]
    MissingGhsa { id: AdvisoryId, module_name: String },

    #[display("Failed to request the audit endpoint (at {url}): {source}")]
    #[diagnostic(code(ERR_PNPM_AUDIT_BAD_RESPONSE))]
    Network {
        url: String,
        #[error(source)]
        source: reqwest::Error,
    },

    #[display(
        "The audit endpoint (at {url}) returned invalid JSON: {reason}. Response body: {body}"
    )]
    #[diagnostic(code(ERR_PNPM_AUDIT_BAD_RESPONSE))]
    InvalidJson { url: String, reason: String, body: String },

    #[display(
        "The audit endpoint (at {url}) returned an unexpected body. Expected an object keyed by package name; got: {body}"
    )]
    #[diagnostic(code(ERR_PNPM_AUDIT_BAD_RESPONSE))]
    UnexpectedBody { url: String, body: String },

    #[display("The audit endpoint (at {url}) doesn't exist.")]
    #[diagnostic(
        code(ERR_PNPM_AUDIT_ENDPOINT_NOT_EXISTS),
        help(
            "This issue is probably because you are using a private npm registry and that endpoint doesn't have an implementation of audit."
        )
    )]
    EndpointNotExists { url: String },

    #[display("The audit endpoint (at {url}) responded with {status}: {body}")]
    #[diagnostic(code(ERR_PNPM_AUDIT_BAD_RESPONSE))]
    BadStatus { url: String, status: u16, body: String },
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct AuditReport {
    pub(crate) advisories: BTreeMap<String, AuditAdvisory>,
    pub(crate) metadata: AuditMetadata,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct AuditMetadata {
    pub(crate) vulnerabilities: AuditVulnerabilityCounts,
    pub(crate) dependencies: usize,
    #[serde(rename = "devDependencies")]
    pub(crate) dev_dependencies: usize,
    #[serde(rename = "optionalDependencies")]
    pub(crate) optional_dependencies: usize,
    #[serde(rename = "totalDependencies")]
    pub(crate) total_dependencies: usize,
}

#[derive(Debug, Default, Clone, Serialize)]
pub(crate) struct AuditVulnerabilityCounts {
    pub(crate) info: usize,
    pub(crate) low: usize,
    pub(crate) moderate: usize,
    pub(crate) high: usize,
    pub(crate) critical: usize,
    /// Absent when zero, so the counts keep the npm audit shape.
    #[serde(skip_serializing_if = "is_zero")]
    pub(crate) unknown: usize,
}

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde skip_serializing_if is called as f(&field)"
)]
fn is_zero(count: &usize) -> bool {
    *count == 0
}

impl AuditVulnerabilityCounts {
    pub(crate) fn increment(&mut self, severity: AdvisorySeverity) {
        match severity {
            AdvisorySeverity::Info => self.info += 1,
            AdvisorySeverity::Low => self.low += 1,
            AdvisorySeverity::Moderate => self.moderate += 1,
            AdvisorySeverity::High => self.high += 1,
            AdvisorySeverity::Critical => self.critical += 1,
            AdvisorySeverity::Unknown => self.unknown += 1,
        }
    }

    pub(crate) fn total(&self) -> usize {
        self.info + self.low + self.moderate + self.high + self.critical + self.unknown
    }

    pub(crate) fn entries(&self) -> [(AdvisorySeverity, usize); 6] {
        [
            (AdvisorySeverity::Info, self.info),
            (AdvisorySeverity::Low, self.low),
            (AdvisorySeverity::Moderate, self.moderate),
            (AdvisorySeverity::High, self.high),
            (AdvisorySeverity::Critical, self.critical),
            (AdvisorySeverity::Unknown, self.unknown),
        ]
    }
}

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(
    dylint_lib = "perfectionist",
    expect(
        perfectionist::too_many_struct_fields,
        reason = "The fields mirror the npm audit advisory JSON format."
    )
)]
pub(crate) struct AuditAdvisory {
    pub(crate) findings: Vec<AuditFinding>,
    pub(crate) id: AdvisoryId,
    pub(crate) title: String,
    pub(crate) module_name: String,
    pub(crate) vulnerable_versions: String,
    pub(crate) patched_versions: Option<String>,
    /// True when `patched_versions` was inferred but then dropped because no
    /// published version satisfies it. Distinguishes "no fix shipped yet"
    /// from "no fix could be inferred" in the report.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) patched_versions_unpublished: Option<bool>,
    pub(crate) severity: AdvisorySeverity,
    pub(crate) cwe: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) cvss: Option<AuditCvss>,
    pub(crate) github_advisory_id: String,
    pub(crate) url: String,
}

/// The CVSS rating the registry sent with an advisory.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AuditCvss {
    pub(crate) score: f64,
    pub(crate) vector_string: Option<String>,
}

impl AuditCvss {
    /// `None` when the registry's rating does not have the expected shape.
    fn from_raw(value: serde_json::Value) -> Option<Self> {
        // The derived deserializer also accepts a positional array.
        if !value.is_object() {
            return None;
        }
        serde_json::from_value(value).ok()
    }
}

/// The id an advisory is reported under, and its key in
/// [`AuditReport::advisories`]. npm sends a number, while other registries
/// may use their own string ids or send none.
#[derive(Debug, Display, Clone, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub(crate) enum AdvisoryId {
    Number(u64),
    String(String),
}

impl AdvisoryId {
    /// The registry's id, or one derived from the advisory's other fields
    /// when the registry sent no usable id.
    fn from_raw(raw: &RawBulkAdvisory, module_name: &str) -> Self {
        raw.id
            .as_ref()
            .and_then(Self::from_json)
            .unwrap_or_else(|| Self::derive(raw, module_name))
    }

    fn from_json(value: &serde_json::Value) -> Option<Self> {
        match value {
            serde_json::Value::Number(number) => number.as_u64().map(Self::Number),
            serde_json::Value::String(text) if !text.trim().is_empty() => {
                Some(Self::String(text.clone()))
            }
            _ => None,
        }
    }

    fn derive(raw: &RawBulkAdvisory, module_name: &str) -> Self {
        let ghsa_id = raw.url
            .as_deref()
            .map(derive_github_advisory_id)
            .unwrap_or_default();
        Self::String(if ghsa_id.is_empty() {
            format!("{module_name}@{}", raw.vulnerable_versions)
        } else {
            ghsa_id
        })
    }
}

/// Collects advisories under distinct ids, so that none replaces another in
/// the report.
#[derive(Default)]
struct AdvisoriesById {
    advisories: BTreeMap<String, AuditAdvisory>,
    /// The suffix to try next for each repeated id. Without it, a response
    /// that repeats one id many times rescans the suffixes in use every time.
    next_suffixes: HashMap<String, usize>,
}

impl AdvisoriesById {
    /// Adds `advisory`, with a numeric suffix on its id when the id is taken.
    fn insert(&mut self, mut advisory: AuditAdvisory) {
        let mut id = advisory.id.to_string();
        if self.advisories.contains_key(&id) {
            id = self.suffixed(&id);
            advisory.id = AdvisoryId::String(id.clone());
        }
        self.advisories.insert(id, advisory);
    }

    fn suffixed(&mut self, id: &str) -> String {
        let next_suffix = self.next_suffixes.entry(id.to_string()).or_insert(2);
        loop {
            let candidate = format!("{id}#{next_suffix}");
            *next_suffix += 1;
            if !self.advisories.contains_key(&candidate) {
                return candidate;
            }
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct AuditFinding {
    pub(crate) version: String,
    pub(crate) paths: Vec<String>,
    pub(crate) dev: bool,
    pub(crate) optional: bool,
    pub(crate) bundled: bool,
}

#[derive(Debug, Deserialize)]
pub(crate) struct RawBulkAdvisory {
    pub(crate) id: Option<serde_json::Value>,
    pub(crate) url: Option<String>,
    pub(crate) title: Option<String>,
    pub(crate) severity: Option<String>,
    pub(crate) vulnerable_versions: String,
    pub(crate) cwe: Option<Cwe>,
    /// Kept untyped so a registry that sends a malformed rating drops only
    /// the rating, not the whole audit response.
    pub(crate) cvss: Option<serde_json::Value>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub(crate) enum Cwe {
    One(String),
    Many(Vec<String>),
}

impl Cwe {
    pub(crate) fn into_string(self) -> String {
        match self {
            Cwe::One(value) => value,
            Cwe::Many(values) => values.join(", "),
        }
    }
}

pub(crate) fn bulk_response_to_audit_report(
    bulk: BTreeMap<String, Vec<RawBulkAdvisory>>,
    audit_request: &AuditIndexRequest,
    lockfile: &Lockfile,
    env_lockfile: Option<&EnvLockfile>,
    include: Include,
) -> AuditReport {
    let vulnerable_names: HashSet<String> = bulk.keys().cloned().collect();
    let audit_path_index = if vulnerable_names.is_empty() {
        AuditPathIndex::default()
    } else {
        build_audit_path_index(lockfile, env_lockfile, &vulnerable_names, include)
    };
    let mut reported = AdvisoriesById::default();
    let mut vulnerabilities = AuditVulnerabilityCounts::default();

    for (module_name, package_advisories) in bulk {
        let by_version = audit_path_index.get(&module_name);
        for raw in package_advisories {
            let severity = AdvisorySeverity::from_raw(raw.severity.as_deref());
            let findings = build_findings(&raw.vulnerable_versions, by_version);
            if findings.is_empty() {
                continue;
            }
            let id = AdvisoryId::from_raw(&raw, &module_name);
            let advisory = normalize_advisory(raw, id, module_name.clone(), severity, findings);
            vulnerabilities.increment(severity);
            reported.insert(advisory);
        }
    }

    AuditReport {
        advisories: reported.advisories,
        metadata: audit_metadata(audit_request, vulnerabilities),
    }
}

pub(crate) fn empty_audit_report(
    lockfile: &Lockfile,
    env_lockfile: Option<&EnvLockfile>,
    include: Include,
) -> AuditReport {
    let audit_request = lockfile_to_audit_request(lockfile, env_lockfile, include);
    AuditReport {
        advisories: BTreeMap::new(),
        metadata: audit_metadata(&audit_request, AuditVulnerabilityCounts::default()),
    }
}

pub(crate) fn audit_metadata(
    audit_request: &AuditIndexRequest,
    vulnerabilities: AuditVulnerabilityCounts,
) -> AuditMetadata {
    AuditMetadata {
        vulnerabilities,
        dependencies: audit_request.dependencies,
        dev_dependencies: audit_request.dev_dependencies,
        optional_dependencies: audit_request.optional_dependencies,
        total_dependencies: audit_request.total_dependencies,
    }
}

pub(crate) fn build_findings(
    vulnerable_versions: &str,
    by_version: Option<&BTreeMap<String, PathInfo>>,
) -> Vec<AuditFinding> {
    let Some(by_version) = by_version else { return Vec::new() };
    by_version
        .iter()
        .filter(|(version, _)| satisfies_safe(version, vulnerable_versions))
        .map(|(version, info)| AuditFinding {
            version: version.clone(),
            paths: info.paths.clone(),
            dev: info.dev,
            optional: info.optional,
            bundled: false,
        })
        .collect()
}

pub(crate) fn normalize_advisory(
    raw: RawBulkAdvisory,
    id: AdvisoryId,
    module_name: String,
    severity: AdvisorySeverity,
    findings: Vec<AuditFinding>,
) -> AuditAdvisory {
    let url = raw.url.unwrap_or_default();
    AuditAdvisory {
        findings,
        id,
        title: raw.title.unwrap_or_default(),
        module_name,
        vulnerable_versions: raw.vulnerable_versions.clone(),
        patched_versions: infer_patched_versions(&raw.vulnerable_versions),
        patched_versions_unpublished: None,
        severity,
        cwe: raw.cwe.map_or_else(String::new, Cwe::into_string),
        cvss: raw.cvss.and_then(AuditCvss::from_raw),
        github_advisory_id: derive_github_advisory_id(&url),
        url,
    }
}

pub(crate) fn derive_github_advisory_id(url: &str) -> String {
    let Some(idx) = url.to_ascii_uppercase().find("GHSA-") else {
        return String::new();
    };
    let id = url[idx..]
        .split(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '-'))
        .next()
        .unwrap_or_default();
    normalize_ghsa_id(id)
}

pub(crate) fn normalize_ghsa_id(ghsa_id: &str) -> String {
    let trimmed = ghsa_id.trim();
    let Some(dash) = trimmed.find('-') else {
        return trimmed.to_ascii_uppercase();
    };
    format!("{}{}", trimmed[..dash].to_ascii_uppercase(), trimmed[dash..].to_ascii_lowercase())
}

pub(crate) fn truncate_chars(value: &str, max_chars: usize) -> String {
    value.chars().take(max_chars).collect()
}

pub(crate) fn sanitize_response_body(value: &str) -> String {
    sanitize_control_chars(&truncate_chars(value, 500))
}

pub(crate) fn sanitize_control_chars(value: &str) -> String {
    let mut output = String::with_capacity(value.len());
    for ch in value.chars() {
        if ch.is_control() {
            output.extend(ch.escape_unicode());
        } else {
            output.push(ch);
        }
    }
    output
}
