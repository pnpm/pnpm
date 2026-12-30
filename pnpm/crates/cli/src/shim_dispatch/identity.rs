//! Candidate identity: which package provides a bin, and the
//! fingerprint a trust approval is bound to.

use pnpm_crypto_hash::{
    create_hex_hash,
    create_hex_hash_bytes,
    create_hex_hash_from_file,
};
use pnpm_package_manifest::{
    PROJECT_MANIFEST_BASENAMES,
    parse_project_manifest,
};
use serde_json::Value;
use std::path::{
    Path,
    PathBuf,
};

pub(super) const MAX_HASHED_BIN_SIZE: u64 = 1024 * 1024;

pub(super) struct Provider {
    pub(super) name: String,
    pub(super) package_dir: PathBuf,
    pub(super) manifest_hash: String,
}

pub(super) struct LocalBinIdentity {
    pub(super) provider: Provider,
    pub(super) fingerprint: String,
}

/// Resolve a target through aliases/workspace links, then read the nearest
/// package manifest. Package identity comes from the manifest rather than the
/// attacker-controlled alias or shim path.
pub(super) fn provider_of_target(target: &Path) -> Option<Provider> {
    let target = dunce::canonicalize(target).ok()?;
    let package_dir = package_dir_of_target(&target)?;
    let (manifest, manifest_hash) = read_hashed_manifest(&package_dir)?;
    let name = manifest
        .get("name")
        .and_then(Value::as_str)?
        .to_string();
    Some(Provider { name, package_dir, manifest_hash })
}

/// The manifest in `dir` with the hash of its contents. Both come from one
/// read, so an approval bound to the hash covers the values it was given for.
pub(super) fn read_hashed_manifest(dir: &Path) -> Option<(Value, String)> {
    let (path, contents) = PROJECT_MANIFEST_BASENAMES
        .iter()
        .map(|basename| dir.join(basename))
        .find_map(|path| match std::fs::read_to_string(&path) {
            Err(error) if pnpm_fs::is_not_found(&error) => None,
            read => Some((path, read)),
        })?;
    let contents = contents.ok()?;
    let manifest = parse_project_manifest(&path, &contents).ok()?;
    Some((manifest, create_hex_hash_bytes(contents.as_bytes())))
}

pub(super) fn package_dir_of_target(target: &Path) -> Option<PathBuf> {
    for dir in target.parent()?.ancestors() {
        if PROJECT_MANIFEST_BASENAMES
            .iter()
            .any(|basename| dir.join(basename).is_file())
        {
            return Some(dir.to_path_buf());
        }
    }
    None
}

pub(super) fn local_bin_identity(bin: &Path, name: &str) -> Option<LocalBinIdentity> {
    let metadata = std::fs::symlink_metadata(bin).ok()?;
    let (target, bin_hash) = if metadata.file_type().is_symlink() {
        let target = std::fs::read_link(bin).ok()?;
        let hash = create_hex_hash(&format!("symlink\0{}", target.display()));
        (target, hash)
    } else {
        shim_target_and_hash(bin, name)?
    };
    let resolved = if target.is_absolute() { target } else { bin.parent()?.join(target) };
    let provider = provider_of_target(&resolved)?;
    let target = dunce::canonicalize(resolved).ok()?;
    let target_stat = file_identity(&target)?;
    let lockfile_hash = project_lockfile_hash(bin);
    let fingerprint = create_hex_hash(&format!(
        "bin\0{name}\0{}\0{}\0{}\0{}\0{}\0{bin_hash}\0{lockfile_hash}",
        provider.name,
        provider.package_dir.display(),
        provider.manifest_hash,
        target.display(),
        target_stat,
    ));
    Some(LocalBinIdentity { provider, fingerprint })
}

/// The target a shim script names, and the fingerprint of the script. The
/// executed flavor can differ from the trailer-carrying sh flavor
/// (`tool.cmd` vs `tool` on Windows), so the fingerprint binds both:
/// replacing either file invalidates an approval.
fn shim_target_and_hash(bin: &Path, name: &str) -> Option<(PathBuf, String)> {
    let script = bin.parent()?.join(name);
    let content = std::fs::read_to_string(&script).ok()?;
    let target = read_shim_target_from_content(&content)?;
    let executed_hash = if script == bin {
        String::new()
    } else {
        let executed_len = std::fs::metadata(bin).ok()?.len();
        small_file_hash(bin, executed_len)?
    };
    Some((target, create_hex_hash(&format!("script\0{content}\0{executed_hash}"))))
}

pub(super) fn project_lockfile_hash(path: &Path) -> String {
    path.ancestors()
        .find_map(|dir| create_hex_hash_from_file(&dir.join("pnpm-lock.yaml")).ok())
        .unwrap_or_else(|| "none".to_string())
}

pub(super) fn file_identity(path: &Path) -> Option<String> {
    let metadata = std::fs::metadata(path).ok()?;
    let modified_ns = metadata
        .modified()
        .ok()
        .map(|modified| modified.duration_since(std::time::UNIX_EPOCH))
        .and_then(Result::ok)
        .map_or(0, |duration| duration.as_nanos());
    #[cfg(unix)]
    let platform_identity = {
        use std::os::unix::fs::MetadataExt as _;
        format!("{}:{}", metadata.dev(), metadata.ino())
    };
    #[cfg(windows)]
    let platform_identity = windows_file_identity(path)?;
    #[cfg(not(any(unix, windows)))]
    let platform_identity = "0";
    let content_hash = small_file_hash(path, metadata.len()).unwrap_or_else(|| "large".to_string());
    Some(format!("{}:{modified_ns}:{platform_identity}:{content_hash}", metadata.len()))
}

pub(super) fn small_file_hash(path: &Path, expected_len: u64) -> Option<String> {
    use std::io::Read as _;

    if expected_len > MAX_HASHED_BIN_SIZE {
        return None;
    }
    let mut bytes = Vec::with_capacity(usize::try_from(expected_len).unwrap_or_default());
    std::fs::File::open(path)
        .ok()?
        .take(MAX_HASHED_BIN_SIZE + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() as u64 <= MAX_HASHED_BIN_SIZE).then(|| create_hex_hash_bytes(&bytes))
}

#[cfg(windows)]
pub(super) fn windows_file_identity(path: &Path) -> Option<String> {
    // The halves of the file index are printed separately because this
    // string feeds the fingerprint a trust decision is stored against;
    // joining them would invalidate every approval already on disk.
    let info = pnpm_ffi_fs::file_information(path).ok()?;
    Some(format!(
        "{}:{}:{}",
        info.volume_serial,
        info.index >> 32,
        info.index & u64::from(u32::MAX),
    ))
}

pub(super) fn read_shim_target_from_content(content: &str) -> Option<PathBuf> {
    content
        .lines()
        .rev()
        .find_map(|line| line.strip_prefix("# cmd-shim-target="))
        .map(PathBuf::from)
}
