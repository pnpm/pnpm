#![cfg_attr(dylint_lib = "perfectionist", feature(register_tool))]
#![cfg_attr(dylint_lib = "perfectionist", register_tool(perfectionist))]

//! The Python package index protocol pnpr speaks.
//!
//! A Python index is the **Simple Repository API**: a project list and one
//! page per project listing its distribution files, served as HTML (PEP 503)
//! or JSON (PEP 691 / PEP 700), plus the **legacy upload API** that `twine`
//! and build front ends POST a `multipart/form-data` file to. This crate
//! holds the protocol pieces the server needs and nothing about storage or
//! routing: project-name normalization, the project document and its two
//! renderings, distribution-filename parsing, and the upload form.

pub mod archive;
pub mod multipart;

pub use core_metadata::CoreMetadata;
pub use pnpr_package_name::PythonNameError as NameError;
pub use project_file::ProjectFile;

mod core_metadata;
mod project_file;

use derive_more::{
    Display,
    Error,
};
use pep440_rs::Version;
use pnpr_package_name::canonicalize_python_name;
use serde::{
    Deserialize,
    Serialize,
};
use serde_json::{
    Value,
    json,
};
use std::{
    collections::{
        BTreeMap,
        BTreeSet,
    },
    fmt::Write as _,
    str::FromStr,
};

/// The URL segment under a registry endpoint where the Simple API lives:
/// `/~<name>/simple/`, `/~<name>/simple/<project>/`.
pub const SIMPLE_PATH: &str = "simple";

/// The URL segment under a registry endpoint that distribution files are
/// served from: `/~<name>/files/<project>/<filename>`.
pub const FILES_PATH: &str = "files";

/// The URL segment under a registry endpoint that accepts uploads:
/// `POST /~<name>/legacy/`.
pub const UPLOAD_PATH: &str = "legacy";

/// The PEP 691 JSON content type of a Simple API page.
pub const JSON_CONTENT_TYPE: &str = "application/vnd.pypi.simple.v1+json";

/// The versioned HTML content type of a Simple API page. Plain `text/html`
/// is served to clients that ask for nothing more specific.
pub const HTML_CONTENT_TYPE: &str = "application/vnd.pypi.simple.v1+html";

/// The Simple API version the JSON pages declare. `1.1` adds the PEP 700
/// `versions`, `size` and `upload-time` keys.
pub const API_VERSION: &str = "1.1";

/// Normalize a project name the PEP 503 way (lowercase, runs of `-`, `_`
/// and `.` collapsed to one `-`), rejecting names PEP 508 does not allow.
/// Every project name in a URL, an upload form, or a filename passes
/// through here, so `Demo_Pkg`, `demo.pkg` and `demo-pkg` are one project.
pub fn normalize_name(raw: &str) -> Result<String, NameError> {
    canonicalize_python_name(raw)
}

/// A version string PEP 440 does not allow.
#[derive(Debug, Display, Error, Clone, PartialEq, Eq)]
#[display("{version:?} is not a valid Python version")]
pub struct VersionError {
    pub version: String,
}

/// Parse a PEP 440 version and return its normalized spelling.
pub fn normalize_version(raw: &str) -> Result<String, VersionError> {
    Version::from_str(raw)
        .map(|version| version.to_string())
        .map_err(|_| VersionError { version: raw.to_string() })
}

/// Whether a file has been yanked (PEP 592): a flag, or the reason.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Yanked {
    Flag(bool),
    Reason(String),
}

impl Default for Yanked {
    fn default() -> Self {
        Self::Flag(false)
    }
}

impl Yanked {
    #[must_use]
    pub fn is_yanked(&self) -> bool {
        !matches!(self, Yanked::Flag(false))
    }
}

pub const PROJECT_DOCUMENT_FORMAT_VERSION: u32 = 2;

const fn default_format_version() -> u32 {
    PROJECT_DOCUMENT_FORMAT_VERSION
}

/// A project's file listing: the document pnpr stores per hosted project,
/// and the shape it reads an upstream PEP 691 page into (the page's extra
/// keys are ignored).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectDocument {
    #[serde(rename = "formatVersion", default = "default_format_version")]
    pub format_version: u32,
    pub name: String,
    #[serde(default)]
    pub files: Vec<ProjectFile>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    /// Filenames permanently reserved after an administrator deletes them.
    pub deleted_files: BTreeSet<String>,
    /// The account IDs that may publish to this project, recorded by its first
    /// publish. When empty, `$owners` admits only admins.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub owners: Vec<String>,
}

impl ProjectDocument {
    #[must_use]
    pub fn new(name: String) -> Self {
        Self {
            format_version: PROJECT_DOCUMENT_FORMAT_VERSION,
            name,
            files: Vec::new(),
            deleted_files: BTreeSet::new(),
            owners: Vec::new(),
        }
    }

    pub fn parse(bytes: &[u8]) -> Result<Self, serde_json::Error> {
        serde_json::from_slice(bytes)
    }

    #[must_use]
    #[expect(
        clippy::missing_panics_doc,
        reason = "every map in a project document has string keys, so it always serializes"
    )]
    pub fn to_bytes(&self) -> Vec<u8> {
        serde_json::to_vec(self).expect("project document serializes")
    }

    #[must_use]
    pub fn file(&self, filename: &str) -> Option<&ProjectFile> {
        self.files
            .iter()
            .find(|file| file.filename == filename)
    }

    /// The distinct versions the listed files belong to, oldest first, for
    /// the PEP 700 `versions` key. Files whose names do not parse are
    /// skipped rather than failing the page.
    #[must_use]
    pub fn versions(&self) -> Vec<String> {
        let mut versions: Vec<Version> = self.files
            .iter()
            .filter_map(|file| parse_distribution_filename(&file.filename).ok())
            .filter_map(|distribution| Version::from_str(&distribution.version).ok())
            .collect();
        versions.sort();
        versions.dedup();
        versions
            .iter()
            .map(ToString::to_string)
            .collect()
    }

    /// The PEP 691 JSON page, with every file served from
    /// `<file_base>/<filename>`.
    #[must_use]
    pub fn render_json(&self, file_base: &str) -> Value {
        let files: Vec<Value> = self.files
            .iter()
            .map(|file| file.render_json(file_base))
            .collect();
        json!({
            "meta": { "api-version": API_VERSION },
            "name": self.name,
            "versions": self.versions(),
            "files": files,
        })
    }

    /// The PEP 503 HTML page, with every file served from
    /// `<file_base>/<filename>` and its SHA-256 in the URL fragment.
    #[must_use]
    pub fn render_html(&self, file_base: &str) -> String {
        let mut html = String::new();
        let _ = write!(
            html,
            "<!DOCTYPE html>\n<html>\n<head>\n<meta name=\"pypi:repository-version\" \
             content=\"1.1\">\n<title>Links for {name}</title>\n</head>\n<body>\n<h1>Links for \
             {name}</h1>\n",
            name = escape_html(&self.name),
        );
        for file in &self.files {
            let mut href = file_url(file_base, &file.filename);
            if let Some(sha256) = file.sha256() {
                let _ = write!(href, "#sha256={sha256}");
            }
            let _ = write!(html, r#"<a href="{}""#, escape_html(&href));
            if let Some(requires_python) = &file.requires_python {
                let _ = write!(html, r#" data-requires-python="{}""#, escape_html(requires_python));
            }
            file.render_metadata_attributes(&mut html);
            match &file.yanked {
                Yanked::Flag(false) => {}
                Yanked::Flag(true) => html.push_str(r#" data-yanked="""#),
                Yanked::Reason(reason) => {
                    let _ = write!(html, r#" data-yanked="{}""#, escape_html(reason));
                }
            }
            let _ = writeln!(html, ">{}</a><br />", escape_html(&file.filename));
        }
        html.push_str("</body>\n</html>\n");
        html
    }
}

fn file_url(file_base: &str, filename: &str) -> String {
    format!("{}/{}", file_base.trim_end_matches('/'), pnpm_network::encode_uri_component(filename))
}

/// The PEP 691 JSON project list, with every project page at
/// `<simple_base>/<name>/`.
#[must_use]
pub fn render_project_list_json<'name>(names: impl IntoIterator<Item = &'name str>) -> Value {
    let projects: Vec<Value> = names
        .into_iter()
        .map(|name| json!({ "name": name }))
        .collect();
    json!({ "meta": { "api-version": API_VERSION }, "projects": projects })
}

/// The PEP 503 HTML project list, with every project page at
/// `<simple_base>/<name>/`.
#[must_use]
pub fn render_project_list_html<'name>(
    simple_base: &str,
    names: impl IntoIterator<Item = &'name str>,
) -> String {
    let mut html = String::from(
        "<!DOCTYPE html>\n<html>\n<head>\n<meta name=\"pypi:repository-version\" \
         content=\"1.1\">\n<title>Simple index</title>\n</head>\n<body>\n",
    );
    for name in names {
        let _ = writeln!(
            html,
            r#"<a href="{}/{}/">{}</a><br />"#,
            escape_html(simple_base.trim_end_matches('/')),
            escape_html(name),
            escape_html(name),
        );
    }
    html.push_str("</body>\n</html>\n");
    html
}

/// Escape text for an HTML text node or a double-quoted attribute value.
#[must_use]
pub fn escape_html(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&#39;"),
            other => escaped.push(other),
        }
    }
    escaped
}

/// Whether a request's `Accept` header prefers the PEP 691 JSON page over
/// HTML: the JSON type is listed with a non-zero quality at least as high as
/// any HTML type's. `*/*` alone does not select JSON, since browsers and
/// unaware clients send it.
#[must_use]
pub fn wants_json(accept: Option<&str>) -> bool {
    let Some(accept) = accept else { return false };
    let json = quality(accept, JSON_CONTENT_TYPE);
    let html = [HTML_CONTENT_TYPE, "text/html"]
        .into_iter()
        .filter_map(|media| media_quality(accept, media))
        .fold(0.0_f32, f32::max);
    json.is_some_and(|json| json > 0.0 && json >= html)
}

/// Whether the versioned HTML type has positive quality at least as high
/// as plain HTML in the request's `Accept` header.
#[must_use]
pub fn wants_versioned_html(accept: Option<&str>) -> bool {
    accept.is_some_and(|accept| {
        quality(accept, HTML_CONTENT_TYPE)
            .is_some_and(|quality| {
                quality > 0.0 && quality >= media_quality(accept, "text/html").unwrap_or(0.0)
            })
    })
}

fn media_quality(accept: &str, media: &str) -> Option<f32> {
    let (kind, _) = media.split_once('/')?;
    quality(accept, media)
        .or_else(|| quality(accept, &format!("{kind}/*")))
        .or_else(|| quality(accept, "*/*"))
}

/// The quality an `Accept` header assigns to exactly `media`, `None` when
/// the type is not listed. A listed type without `q` has quality 1.
fn quality(accept: &str, media: &str) -> Option<f32> {
    accept
        .split(',')
        .filter_map(|entry| {
            let mut parameters = entry.split(';');
            let listed = parameters.next()?.trim();
            if !listed.eq_ignore_ascii_case(media) {
                return None;
            }
            let weight = parameters
                .map(str::trim)
                .filter_map(|trimmed| trimmed.split_once('='))
                .find(|(name, _)| name.trim().eq_ignore_ascii_case("q"))
                .map_or(1.0, |(_, value)| {
                    value
                        .trim()
                        .parse::<f32>()
                        .ok()
                        .filter(|weight| (0.0..=1.0).contains(weight))
                        .unwrap_or(0.0)
                });
            Some(weight)
        })
        .fold(None, |best: Option<f32>, q| Some(best.map_or(q, |best| best.max(q))))
}

/// The kind of distribution a filename denotes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DistributionKind {
    Wheel,
    Sdist,
}

/// The project and version a distribution filename encodes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Distribution {
    /// The normalized project name.
    pub name: String,
    /// The version as spelled in the filename.
    pub version: String,
    pub kind: DistributionKind,
}

/// A filename that is not a wheel or sdist.
#[derive(Debug, Display, Error, Clone, PartialEq, Eq)]
#[display("{filename:?} is not a wheel or source distribution filename")]
pub struct FilenameError {
    pub filename: String,
}

/// Parse a wheel (`name-version(-build)?-py-abi-platform.whl`) or sdist
/// (`name-version.tar.gz` / `.zip`) filename. The name is normalized and
/// the version must be PEP 440. A wheel's build tag starts with a digit,
/// and each of its tags is a `.`-separated set of non-empty
/// `[A-Za-z0-9_]` tags, as the binary distribution format specifies.
pub fn parse_distribution_filename(filename: &str) -> Result<Distribution, FilenameError> {
    let invalid = || FilenameError { filename: filename.to_string() };
    if filename.contains(['/', '\\']) {
        return Err(invalid());
    }
    let (name, version, kind) = if let Some(stem) = filename.strip_suffix(".whl") {
        let parts: Vec<&str> = stem.split('-').collect();
        let (name, version, build, tags) = match parts.as_slice() {
            [name, version, python, abi, platform] => {
                (*name, *version, None, [*python, *abi, *platform])
            }
            [name, version, build, python, abi, platform] => {
                (*name, *version, Some(*build), [*python, *abi, *platform])
            }
            _ => return Err(invalid()),
        };
        if build.is_some_and(|build| !is_build_tag(build))
            || !tags.into_iter().all(is_compressed_tag_set)
        {
            return Err(invalid());
        }
        (name, version, DistributionKind::Wheel)
    } else if let Some(stem) = filename
        .strip_suffix(".tar.gz")
        .or_else(|| filename.strip_suffix(".zip"))
    {
        let (name, version) = stem.rsplit_once('-').ok_or_else(invalid)?;
        (name, version, DistributionKind::Sdist)
    } else {
        return Err(invalid());
    };
    let name = normalize_name(name).map_err(|_| invalid())?;
    Version::from_str(version).map_err(|_| invalid())?;
    Ok(Distribution { name, version: version.to_string(), kind })
}

fn is_build_tag(build: &str) -> bool {
    build.starts_with(|first: char| first.is_ascii_digit())
        && build
            .chars()
            .all(|char| char.is_ascii_alphanumeric() || char == '_' || char == '.')
}

fn is_compressed_tag_set(tag_set: &str) -> bool {
    tag_set
        .split('.')
        .all(|tag| {
            !tag.is_empty()
                && tag
                    .chars()
                    .all(|char| char.is_ascii_alphanumeric() || char == '_')
        })
}

/// A legacy-API upload request that cannot be accepted.
#[derive(Debug, Display, Error, Clone, PartialEq, Eq)]
pub enum UploadError {
    #[display("upload form field `:action` must be `file_upload`")]
    NotAFileUpload,
    #[display("upload form field `protocol_version` must be `1`")]
    UnsupportedProtocolVersion,
    #[display("upload form is missing the `{_0}` field")]
    MissingField(#[error(not(source))] &'static str),
    #[display("upload form field `{_0}` is not valid UTF-8")]
    NotText(#[error(not(source))] &'static str),
    #[display("upload form field `content` carries no filename")]
    MissingFilename,
}

/// The fields of a legacy-API file upload the server acts on. Metadata
/// fields beyond these are accepted and ignored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Upload<Content> {
    pub name: String,
    pub version: String,
    /// `bdist_wheel` or `sdist`.
    pub filetype: String,
    pub filename: String,
    pub content: Content,
    pub sha256_digest: Option<String>,
    pub requires_python: Option<String>,
}

impl<Content> Upload<Content> {
    /// Transform the uploaded distribution payload without copying metadata fields.
    pub fn map_content<Next>(self, map: impl FnOnce(Content) -> Next) -> Upload<Next> {
        Upload {
            name: self.name,
            version: self.version,
            filetype: self.filetype,
            filename: self.filename,
            content: map(self.content),
            sha256_digest: self.sha256_digest,
            requires_python: self.requires_python,
        }
    }
}

/// Read a legacy-API upload out of its parsed `multipart/form-data` parts.
pub fn parse_upload<'body>(
    parts: &[multipart::FormPart<'body>],
) -> Result<Upload<&'body [u8]>, UploadError> {
    let mut fields: BTreeMap<&str, &multipart::FormPart<'body>> = BTreeMap::new();
    for part in parts {
        fields.entry(part.name).or_insert(part);
    }
    if read_text_field(&fields, ":action")? != Some("file_upload") {
        return Err(UploadError::NotAFileUpload);
    }
    if read_text_field(&fields, "protocol_version")?.is_some_and(|version| version != "1") {
        return Err(UploadError::UnsupportedProtocolVersion);
    }
    let name = read_text_field(&fields, "name")?
        .ok_or(UploadError::MissingField("name"))?
        .to_string();
    let version = read_text_field(&fields, "version")?
        .ok_or(UploadError::MissingField("version"))?
        .to_string();
    let filetype = read_text_field(&fields, "filetype")?
        .ok_or(UploadError::MissingField("filetype"))?
        .to_string();
    let sha256_digest = read_text_field(&fields, "sha256_digest")?
        .filter(|digest| !digest.is_empty())
        .map(str::to_ascii_lowercase);
    let requires_python = read_text_field(&fields, "requires_python")?
        .filter(|value| !value.is_empty())
        .map(ToString::to_string);
    let content = fields
        .get("content")
        .ok_or(UploadError::MissingField("content"))?;
    let filename = content.filename.ok_or(UploadError::MissingFilename)?.to_string();
    Ok(Upload {
        name,
        version,
        filetype,
        filename,
        content: content.data,
        sha256_digest,
        requires_python,
    })
}

fn read_text_field<'body>(
    fields: &BTreeMap<&str, &multipart::FormPart<'body>>,
    name: &'static str,
) -> Result<Option<&'body str>, UploadError> {
    fields
        .get(name)
        .map(|part| std::str::from_utf8(part.data).map_err(|_| UploadError::NotText(name)))
        .transpose()
}

#[cfg(test)]
mod tests;
