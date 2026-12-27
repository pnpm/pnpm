use super::{
    DEFAULT_INDENT,
    InitOptions,
    PackageManifest,
    PackageManifestError,
    blank_lines::BlankLines,
    convert_engines_runtime_to_dependencies,
};
use serde::Serialize;
use serde_json::Value;
use std::{
    fs,
    io,
    io::Write,
    path::{
        Path,
        PathBuf,
    },
};

#[derive(Clone)]
pub(super) struct ManifestFormatting {
    insert_final_newline: bool,
    crlf: bool,
    /// One indentation level. Empty for a single-line source document,
    /// which then round-trips back to its compact form.
    indent: String,
    /// The blank lines of a JSON source file, restored on save.
    blank_lines: BlankLines,
}

impl ManifestFormatting {
    pub(super) fn in_memory() -> Self {
        Self {
            insert_final_newline: true,
            crlf: false,
            indent: DEFAULT_INDENT.to_string(),
            blank_lines: BlankLines::default(),
        }
    }

    pub(super) fn detect(path: &Path, raw_contents: &str, stripped_contents: &str) -> Self {
        let blank_lines = if is_yaml_path(path) || is_json5_path(path) {
            BlankLines::default()
        } else {
            BlankLines::detect(stripped_contents)
        };
        Self {
            insert_final_newline: stripped_contents.ends_with('\n'),
            crlf: raw_contents.contains("\r\n"),
            indent: detect_indent(stripped_contents).to_string(),
            blank_lines,
        }
    }

    fn serialize(&self, path: &Path, value: &Value) -> Result<String, PackageManifestError> {
        let mut contents = if is_yaml_path(path) {
            serialize_yaml(path, value)?
        } else {
            let mut contents = if is_json5_path(path) {
                serialize_json5(path, value, &self.indent)?
            } else {
                self.blank_lines.restore(&serialize_with_indent(value, &self.indent)?)
            };
            if self.insert_final_newline {
                contents.push('\n');
            }
            contents
        };
        if self.crlf {
            contents = normalize_crlf(&contents);
        }
        Ok(contents)
    }

    pub(super) fn write(&mut self, path: &Path, value: &Value) -> Result<(), PackageManifestError> {
        let contents = self.serialize(path, value)?;
        PackageManifest::write_atomic(path, &contents)?;
        if !is_yaml_path(path) && !is_json5_path(path) {
            self.blank_lines = BlankLines::detect(&contents);
        }
        Ok(())
    }
}

const DEPENDENCY_FIELDS: [&str; 4] =
    ["dependencies", "devDependencies", "optionalDependencies", "peerDependencies"];

/// The dependency fields `manifest` declares as empty objects. A save keeps
/// these in place and only drops a field pnpm itself emptied.
pub(super) fn empty_dependency_fields(manifest: &Value) -> Vec<&'static str> {
    DEPENDENCY_FIELDS
        .into_iter()
        .filter(|field| matches!(manifest.get(field), Some(Value::Object(deps)) if deps.is_empty()))
        .collect()
}

/// pnpm's on-write manifest normalization: within each dependency field,
/// sort the entries by name, and drop the field entirely when it holds no
/// entries, unless `keep_empty` lists it.
pub(super) fn normalize_dependency_fields(manifest: &mut Value, keep_empty: &[&str]) {
    let Some(manifest) = manifest.as_object_mut() else { return };
    for field in DEPENDENCY_FIELDS {
        let is_empty_object = match manifest.get_mut(field) {
            Some(Value::Object(deps)) => {
                deps.sort_keys();
                deps.is_empty()
            }
            _ => continue,
        };
        if is_empty_object && !keep_empty.contains(&field) {
            manifest.shift_remove(field);
        }
    }
}

/// The indentation unit of a JSON document: the leading whitespace of its
/// first indented line. Empty for a single-line (or unindented) document,
/// which then round-trips back to its compact form.
fn detect_indent(contents: &str) -> &str {
    contents
        .lines()
        .find_map(|line| {
            let trimmed = line.trim_start_matches([' ', '\t']);
            (!trimmed.is_empty() && trimmed.len() < line.len()).then(|| {
                &line[..line.len() - trimmed.len()]
            })
        })
        .unwrap_or("")
}

/// Serialize with the manifest's own indentation unit; an empty unit
/// produces a compact single-line document. At most the first 10
/// characters of the unit are used (the cap `JSON.stringify` applies to
/// its `space` argument, which pnpm writes manifests through) so a
/// pathologically indented source file can't amplify the output.
pub(super) fn serialize_with_indent(
    value: &Value,
    indent: &str,
) -> Result<String, serde_json::Error> {
    if indent.is_empty() {
        return serde_json::to_string(value);
    }
    let indent = match indent.char_indices().nth(10) {
        Some((cap, _)) => &indent[..cap],
        None => indent,
    };
    let mut out = Vec::new();
    let formatter = serde_json::ser::PrettyFormatter::with_indent(indent.as_bytes());
    let mut serializer = serde_json::Serializer::with_formatter(&mut out, formatter);
    value.serialize(&mut serializer)?;
    Ok(String::from_utf8(out).expect("serde_json emits UTF-8"))
}

/// Read `<dir>/package.json` if it exists, returning `Ok(None)` when the file
/// is absent. Other IO errors and JSON parse errors propagate.
pub fn safe_read_package_json_from_dir(dir: &Path) -> Result<Option<Value>, PackageManifestError> {
    let path = dir.join("package.json");
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(err) if pnpm_fs::is_not_found(&err) => return Ok(None),
        Err(source) => return Err(PackageManifestError::Read { path, source }),
    };
    parse_manifest(&text)
        .map(Some)
        .map_err(|source| PackageManifestError::Parse { path, source })
}

/// Parse the contents of a `package.json`.
///
/// A leading UTF-8 byte order mark is dropped before parsing: editors
/// and publishers do write manifests with one (npm ships such packages),
/// `serde_json` rejects it, and pnpm decodes every manifest through
/// `strip-bom`/`TextDecoder`, which drop it. Route every manifest parse
/// through here so both stacks accept the same files.
pub fn parse_manifest(contents: &str) -> serde_json::Result<Value> {
    serde_json::from_str(strip_utf8_bom(contents))
}

/// [`parse_manifest`] for manifest bytes that have not been decoded yet,
/// such as an entry read straight out of a tarball.
pub fn parse_manifest_bytes(bytes: &[u8]) -> serde_json::Result<Value> {
    serde_json::from_slice(bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes))
}

pub(super) fn strip_utf8_bom(contents: &str) -> &str {
    contents.strip_prefix('\u{feff}').unwrap_or(contents)
}

pub(super) fn invalid_root_error(path: &Path) -> PackageManifestError {
    if is_yaml_path(path) {
        PackageManifestError::InvalidAttribute(format!(
            "{}: the manifest root must be an object",
            path.display(),
        ))
    } else {
        PackageManifestError::InvalidRoot { path: path.to_path_buf() }
    }
}

/// Parse the contents of the project manifest at `path`, whose basename
/// selects the format. The root must be an object, and an empty YAML document
/// is an empty manifest.
pub fn parse_project_manifest(path: &Path, contents: &str) -> Result<Value, PackageManifestError> {
    let contents = strip_utf8_bom(contents);
    let value = if is_yaml_path(path) {
        pnpm_yaml_document_sync::parse(contents)
            .map_err(|source| PackageManifestError::ParseYaml {
                path: path.to_path_buf(),
                source,
            })?
    } else if is_json5_path(path) {
        crate::json5::parse(contents)
            .map_err(|source| PackageManifestError::ParseJson5 {
                path: path.to_path_buf(),
                source,
            })?
    } else {
        parse_manifest(contents)
            .map_err(|source| PackageManifestError::Parse { path: path.to_path_buf(), source })?
    };
    if is_yaml_path(path) && value.is_null() {
        return Ok(serde_json::json!({}));
    }
    if !value.is_object() {
        return Err(invalid_root_error(path));
    }
    Ok(value)
}

impl PackageManifest {
    pub(super) fn write_to_file(
        path: &Path,
        manifest: &Value,
    ) -> Result<String, PackageManifestError> {
        let contents = if is_yaml_path(path) {
            let mut contents = pnpm_yaml_document_sync::serialize(manifest)
                .map_err(|source| PackageManifestError::EditYaml {
                    path: path.to_path_buf(),
                    source,
                })?;
            if contents.ends_with('\n') {
                contents.pop();
            }
            contents
        } else {
            serialize_with_indent(manifest, DEFAULT_INDENT)?
        };
        Self::write_atomic(path, &format!("{contents}\n"))?;
        Ok(contents)
    }

    /// The permissions of the file at `path`, or `None` where nothing is
    /// there yet.
    fn existing_permissions(path: &Path) -> io::Result<Option<pnpm_fs::CopyPermissions>> {
        #[cfg(not(target_os = "wasi"))]
        let read =
            fs::metadata(path).map(|metadata| pnpm_fs::CopyPermissions::of_metadata(&metadata));
        #[cfg(target_os = "wasi")]
        let read = pnpm_fs::copy_permissions(path);
        match read {
            Ok(permissions) => Ok(Some(permissions)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// Write `contents` to `path` atomically: a sibling temp file is written
    /// and fsynced, then renamed over `path`. A crash or write error therefore
    /// never leaves a truncated or partial manifest behind, matching the
    /// `write-file-atomic` guarantee. New Unix files respect the process umask;
    /// existing files keep their permissions.
    pub(super) fn write_atomic(path: &Path, contents: &str) -> io::Result<()> {
        Self::write_atomic_bytes(path, contents.as_bytes())
    }

    /// Write `contents` to `path` atomically, preserving existing file
    /// permissions where supported.
    pub fn write_atomic_bytes(path: &Path, contents: &[u8]) -> io::Result<()> {
        let dir = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let permissions = Self::existing_permissions(path)?;
        #[cfg(target_os = "wasi")]
        let mut tmp = tempfile::Builder::new()
            .make_in(dir, |temporary| {
                pnpm_fs::create_new_with_mode(
                    temporary,
                    permissions.as_ref().map_or(0o666, pnpm_fs::CopyPermissions::mode),
                )
            })?;
        #[cfg(unix)]
        let mut tmp = {
            let mode = permissions
                .as_ref()
                .map_or(0o666, |existing| existing.mode() & 0o777);
            pnpm_fs::named_tempfile_with_mode_in(dir, mode)?
        };
        #[cfg(not(any(unix, target_os = "wasi")))]
        let mut tmp = pnpm_fs::umask_named_tempfile_in(dir)?;
        tmp.write_all(contents)?;
        if let Some(permissions) = permissions {
            permissions.apply_to_file(tmp.as_file())?;
        }
        pnpm_fs::sync_file(tmp.as_file())?;
        tmp.persist(path).map_err(|err| err.error)?;
        Ok(())
    }

    pub(super) fn read_from_file(path: PathBuf) -> Result<PackageManifest, PackageManifestError> {
        let (mut value, formatting) = read_raw_project_manifest(&path)?;
        let mut on_disk = value.clone();
        let empty_dependency_fields = empty_dependency_fields(&value);
        normalize_dependency_fields(&mut on_disk, &empty_dependency_fields);
        convert_engines_runtime_to_dependencies(&mut value, "devEngines", "devDependencies");
        convert_engines_runtime_to_dependencies(&mut value, "engines", "dependencies");
        Ok(PackageManifest {
            path,
            value,
            formatting,
            on_disk: Some(on_disk),
            runtime_policy: None,
            empty_dependency_fields,
        })
    }

    pub fn from_path(path: PathBuf) -> Result<PackageManifest, PackageManifestError> {
        // The read itself answers existence: a NotFound maps to the
        // same missing-manifest error a pre-check would raise, without
        // paying a stat before every successful read.
        let rendered_path = path.display().to_string();
        map_not_found_to_missing_manifest(rendered_path, PackageManifest::read_from_file(path))
    }

    /// The manifest at `path`, or the scaffold [`Self::create_if_needed`]
    /// would write there. The scaffold stays in memory until the caller
    /// saves it.
    pub fn load_or_init(path: PathBuf) -> Result<PackageManifest, PackageManifestError> {
        if !path.exists() {
            let scaffold = PackageManifest::init_value_for(&path, InitOptions::default());
            return Ok(PackageManifest::from_value(path, scaffold));
        }
        PackageManifest::from_path(path)
    }

    pub fn create_if_needed(path: PathBuf) -> Result<PackageManifest, PackageManifestError> {
        if !path.exists() {
            let scaffold = PackageManifest::init_value_for(&path, InitOptions::default());
            PackageManifest::write_to_file(&path, &scaffold)?;
        }
        // Read the scaffold back rather than assembling the manifest by
        // hand, so its formatting and no-op-save baseline are derived from
        // the file the same way as for a pre-existing manifest.
        PackageManifest::read_from_file(path)
    }
}

pub(super) fn read_raw_project_manifest(
    path: &Path,
) -> Result<(Value, ManifestFormatting), PackageManifestError> {
    let raw_contents = fs::read_to_string(path)?;
    let stripped_contents = strip_utf8_bom(&raw_contents);
    let value = parse_project_manifest(path, stripped_contents)?;
    let formatting = ManifestFormatting::detect(path, &raw_contents, stripped_contents);
    Ok((value, formatting))
}

pub(super) fn map_not_found_to_missing_manifest<Manifest>(
    rendered_path: String,
    result: Result<Manifest, PackageManifestError>,
) -> Result<Manifest, PackageManifestError> {
    result.map_err(|error| match error {
        PackageManifestError::Io(io_error) if io_error.kind() == io::ErrorKind::NotFound => {
            PackageManifestError::NoImporterManifestFound(rendered_path)
        }
        other => other,
    })
}

fn is_yaml_path(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("package.yaml"))
}

fn is_json5_path(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("package.json5"))
}

/// Edit the file on disk in place when the CST can parse it, so only the
/// changed values are rewritten. Otherwise re-serialize the whole manifest
/// and carry its comments across.
fn serialize_json5(
    path: &Path,
    value: &Value,
    indent: &str,
) -> Result<String, PackageManifestError> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(crate::json5::stringify(value, indent));
        }
        Err(source) => {
            return Err(PackageManifestError::Read { path: path.to_path_buf(), source });
        }
    };
    // Parsing with the depth-bounded reader first also keeps the CST
    // parser, which recurses without a limit, off deeply nested input.
    let original = parse_project_manifest(path, &text)?;
    let text = strip_utf8_bom(&text);
    if let Some(edited) = crate::json5::sync(text, &original, value)
        && parse_project_manifest(path, &edited).is_ok_and(|edited| edited == *value)
    {
        return Ok(edited
            .strip_suffix('\n')
            .unwrap_or(&edited)
            .to_owned());
    }
    let serialized = crate::json5::stringify(value, indent);
    let restored = crate::json5::restore_comments(text, &serialized);
    if parse_project_manifest(path, &restored)? != *value {
        return Err(PackageManifestError::InvalidAttribute(format!(
            "{}: preserving JSON5 comments changed the manifest value",
            path.display(),
        )));
    }
    Ok(restored)
}

fn serialize_yaml(path: &Path, value: &Value) -> Result<String, PackageManifestError> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return pnpm_yaml_document_sync::serialize(value)
                .map_err(|source| PackageManifestError::EditYaml {
                    path: path.to_path_buf(),
                    source,
                });
        }
        Err(source) => {
            return Err(PackageManifestError::Read { path: path.to_path_buf(), source });
        }
    };
    pnpm_yaml_document_sync::sync(strip_utf8_bom(&text), value)
        .map_err(|source| PackageManifestError::EditYaml { path: path.to_path_buf(), source })
}

pub(super) fn normalize_crlf(input: &str) -> String {
    let mut output = String::with_capacity(input.len() + input.len() / 30);
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            output.push_str("\r\n");
        } else if ch == '\n' {
            output.push_str("\r\n");
        } else {
            output.push(ch);
        }
    }
    output
}
