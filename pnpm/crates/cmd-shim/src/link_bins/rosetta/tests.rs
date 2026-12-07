use super::{
    FsReadHead,
    LinkBinsError,
    Path,
    io,
    reject_intel_mac_executable,
};

const INTEL_MACH_O: &[u8] = &[0xcf, 0xfa, 0xed, 0xfe, 0x07, 0x00, 0x00, 0x01, 0x03, 0x00];
const ARM64_MACH_O: &[u8] = &[0xcf, 0xfa, 0xed, 0xfe, 0x0c, 0x00, 0x00, 0x01, 0x00, 0x00];
const UNIVERSAL_MACH_O: &[u8] = &[0xca, 0xfe, 0xba, 0xbe, 0x00, 0x00, 0x00, 0x02];
const SCRIPT: &[u8] = b"#!/bin/sh\necho hi\n";

/// Serves the file named by the path's last component from the constants
/// above, and reports any other name as missing.
struct Files;
impl FsReadHead for Files {
    fn read_head(path: &Path, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        let bytes = match path.file_name().and_then(|name| name.to_str()) {
            Some("intel") => INTEL_MACH_O,
            Some("arm64") => ARM64_MACH_O,
            Some("universal") => UNIVERSAL_MACH_O,
            Some("script") => SCRIPT,
            Some("short") => &INTEL_MACH_O[..6],
            Some("unreadable") => return Err(io::ErrorKind::PermissionDenied.into()),
            _ => return Err(io::ErrorKind::NotFound.into()),
        };
        let rest = &bytes[usize::try_from(offset).unwrap().min(bytes.len())..];
        let read = rest.len().min(buf.len());
        buf[..read].copy_from_slice(&rest[..read]);
        Ok(read)
    }
}

#[test]
fn rejects_an_intel_mac_executable() {
    let error = reject_intel_mac_executable::<Files>(Path::new("/pkg/intel")).unwrap_err();
    assert!(
        matches!(&error, LinkBinsError::RosettaRequired { path } if path == Path::new("/pkg/intel")),
        "{error:?}",
    );
}

#[test]
fn accepts_targets_that_run_without_rosetta() {
    for name in ["arm64", "universal", "script", "short", "missing"] {
        let target = Path::new("/pkg").join(name);
        assert!(reject_intel_mac_executable::<Files>(&target).is_ok(), "{name}");
    }
}

#[test]
fn reports_a_target_it_cannot_read() {
    let error = reject_intel_mac_executable::<Files>(Path::new("/pkg/unreadable")).unwrap_err();
    assert!(
        matches!(&error, LinkBinsError::ProbeShimSource { path, error }
            if path == Path::new("/pkg/unreadable") && error.kind() == io::ErrorKind::PermissionDenied),
        "{error:?}",
    );
}
