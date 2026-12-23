use super::{
    EncodeMetaError,
    MAX_FRAGMENT_LEN,
    MAX_HEADERS_LEN,
    MAX_INDEX_LEN,
    MIRROR_FORMAT_ID,
    MetaHeaders,
    SaveMetaError,
    read_records::{
        buffer_fragments,
        build_loaded_package,
        held_mirror_file_cap,
    },
    temp_sibling_path,
};
use pnpm_registry::{
    MirrorFile,
    Package,
    PackageVersions,
};
use serde::Serialize;
use serde_json::Value;
use std::{
    borrow::Cow,
    collections::HashMap,
    fs,
    fs::{
        File,
        OpenOptions,
    },
    io::{
        self,
        BufWriter,
        Write,
    },
    path::Path,
};

pub(super) enum TempOpenMode {
    WriteOnly,
    ReadWrite,
}

impl TempOpenMode {
    fn read_access(self) -> bool {
        match self {
            TempOpenMode::WriteOnly => false,
            TempOpenMode::ReadWrite => true,
        }
    }
}

#[derive(Serialize)]
struct MirrorIndexRef<'a> {
    name: &'a str,
    #[serde(rename = "distTags")]
    dist_tags: &'a HashMap<String, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    time: Option<&'a HashMap<String, Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    homepage: &'a Option<String>,
    versions: &'a [(String, u64, u32)],
}

struct FragmentsAndSpans<'a> {
    fragments: Vec<(&'a String, Cow<'a, str>)>,
    spans: Vec<(String, u64, u32)>,
}

pub(super) struct WrittenIndexedMirror {
    file: File,
    fragment_base: usize,
    spans: Vec<(String, u64, u32)>,
    within_record_limits: bool,
}

/// Write an indexed mirror and build a [`Package`] view backed by that open
/// file handle directly, avoiding a second open and index parse.
pub(crate) fn save_meta_indexed_and_load(
    pkg_mirror: &Path,
    meta: &Package,
    headers: &MetaHeaders,
) -> Result<Option<Package>, SaveMetaError> {
    save_meta_indexed_and_load_with_hold_cap(pkg_mirror, meta, headers, held_mirror_file_cap())
}

pub(super) fn save_meta_indexed_and_load_with_hold_cap(
    pkg_mirror: &Path,
    meta: &Package,
    headers: &MetaHeaders,
    hold_cap: usize,
) -> Result<Option<Package>, SaveMetaError> {
    let written = write_indexed_mirror(pkg_mirror, meta, headers, TempOpenMode::ReadWrite)?;
    if !written.within_record_limits {
        return Ok(None);
    }
    let Some(spans) = rebase_spans(written.spans, written.fragment_base) else {
        return Ok(None);
    };
    let versions = match MirrorFile::try_hold(written.file, hold_cap) {
        Ok(held) => PackageVersions::from_file_spans(&held, spans),
        Err(file) => match buffer_fragments(&file, spans) {
            Some(versions) => versions,
            None => return Ok(None),
        },
    };
    Ok(Some(build_loaded_package(
        meta.name.clone(),
        meta.dist_tags.clone(),
        versions,
        meta.time.clone(),
        headers.clone(),
        meta.homepage.clone(),
    )))
}

pub(super) fn write_indexed_mirror(
    pkg_mirror: &Path,
    meta: &Package,
    headers: &MetaHeaders,
    open_mode: TempOpenMode,
) -> Result<WrittenIndexedMirror, SaveMetaError> {
    let headers_json =
        serde_json::to_string(headers).map_err(EncodeMetaError).map_err(SaveMetaError::Encode)?;
    let FragmentsAndSpans { fragments, spans } = collect_fragments_and_spans(meta);
    let index_json = encode_index_json(meta, &spans)?;
    let magic_line = format!("{MIRROR_FORMAT_ID} {} {}\n", headers_json.len(), index_json.len());
    let fragment_base = magic_line.len() + headers_json.len() + index_json.len();
    let within_record_limits =
        headers_json.len() <= MAX_HEADERS_LEN && index_json.len() <= MAX_INDEX_LEN;

    let file = save_meta_with(pkg_mirror, open_mode, |file| {
        write_indexed_bytes(file, &magic_line, &headers_json, &index_json, &fragments)
    })?;
    Ok(WrittenIndexedMirror { file, fragment_base, spans, within_record_limits })
}

fn collect_fragments_and_spans(meta: &Package) -> FragmentsAndSpans<'_> {
    // A version manifest past the loader's fragment bound would be
    // persisted only to be skipped on every read; omit it so the saved and
    // served views agree.
    let fragments: Vec<_> = meta.versions
        .fragments()
        .filter(|(_, json)| u32::try_from(json.len()).is_ok_and(|len| len <= MAX_FRAGMENT_LEN))
        .collect();
    let mut offset = 0;
    #[expect(
        clippy::cast_possible_truncation,
        reason = "`fragments` keeps only a fragment whose length fits `u32`"
    )]
    let spans = fragments
        .iter()
        .map(|(version, json)| {
            let span = ((*version).clone(), offset, json.len() as u32);
            offset += json.len() as u64;
            span
        })
        .collect();
    FragmentsAndSpans { fragments, spans }
}

fn encode_index_json(
    meta: &Package,
    spans: &[(String, u64, u32)],
) -> Result<String, SaveMetaError> {
    serde_json::to_string(&MirrorIndexRef {
        name: &meta.name,
        dist_tags: &meta.dist_tags,
        time: meta.time.as_deref(),
        homepage: &meta.homepage,
        versions: spans,
    })
    .map_err(EncodeMetaError)
    .map_err(SaveMetaError::Encode)
}

fn write_indexed_bytes(
    file: &mut File,
    magic_line: &str,
    headers_json: &str,
    index_json: &str,
    fragments: &[(&String, Cow<'_, str>)],
) -> io::Result<()> {
    let mut writer = BufWriter::new(file);
    writer.write_all(magic_line.as_bytes())?;
    writer.write_all(headers_json.as_bytes())?;
    writer.write_all(index_json.as_bytes())?;
    for (_, json) in fragments {
        writer.write_all(json.as_bytes())?;
    }
    writer.flush()
}

fn rebase_spans(
    spans: Vec<(String, u64, u32)>,
    fragment_base: usize,
) -> Option<Vec<(String, u64, u32)>> {
    let base = u64::try_from(fragment_base).ok()?;
    let mut absolute_spans = Vec::with_capacity(spans.len());
    for (version, offset, len) in spans {
        absolute_spans.push((version, base.checked_add(offset)?, len));
    }
    Some(absolute_spans)
}

/// [`super::save_meta`] with the contents produced by `write` into the temp file.
pub(super) fn save_meta_with(
    pkg_mirror: &Path,
    open_mode: TempOpenMode,
    write: impl FnOnce(&mut File) -> io::Result<()>,
) -> Result<File, SaveMetaError> {
    #[cfg(test)]
    if let Some(error) = super::save_fail::forced_mirror_save_error(pkg_mirror) {
        return Err(error);
    }
    let dir = pkg_mirror.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(dir)
        .map_err(|error| SaveMetaError::CreateDir { dir: dir.to_path_buf(), error })?;
    let temp = temp_sibling_path(pkg_mirror);
    let mut file = OpenOptions::new()
        .read(open_mode.read_access())
        .write(true)
        .create_new(true)
        .open(&temp)
        .map_err(|error| SaveMetaError::WriteTemp { temp: temp.clone(), error })?;
    if let Err(error) = write(&mut file) {
        drop(file);
        let _ = fs::remove_file(&temp);
        return Err(SaveMetaError::WriteTemp { temp, error });
    }
    if let Err(error) = fs::rename(&temp, pkg_mirror) {
        drop(file);
        // Best-effort cleanup so a stale temp doesn't accumulate on
        // a rename failure (e.g. cross-device move on an unusual mount).
        let _ = fs::remove_file(&temp);
        return Err(SaveMetaError::Rename { temp, target: pkg_mirror.to_path_buf(), error });
    }
    Ok(file)
}
