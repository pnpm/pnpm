//! Prefix stripping on tokens whose remainder need not be UTF-8.

use std::ffi::{
    OsStr,
    OsString,
};

/// `token` without `prefix`, keeping the bytes after it as they are, the
/// way clap splits an option from its attached value. `None` when `token`
/// does not start with `prefix`, or on a target that cannot split one that
/// is not UTF-8.
pub(crate) fn strip_prefix(token: &OsStr, prefix: &str) -> Option<OsString> {
    if let Some(text) = token.to_str() {
        return text.strip_prefix(prefix).map(OsString::from);
    }
    #[cfg(any(unix, target_os = "wasi"))]
    {
        #[cfg(unix)]
        use std::os::unix::ffi::OsStrExt as _;
        #[cfg(target_os = "wasi")]
        use std::os::wasi::ffi::OsStrExt as _;
        token
            .as_bytes()
            .strip_prefix(prefix.as_bytes())
            .map(OsStr::from_bytes)
            .map(OsStr::to_os_string)
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::{
            OsStrExt as _,
            OsStringExt as _,
        };
        let wide: Vec<u16> = token.encode_wide().collect();
        let prefix: Vec<u16> = prefix.encode_utf16().collect();
        wide.strip_prefix(prefix.as_slice()).map(OsString::from_wide)
    }
    #[cfg(not(any(unix, target_os = "wasi", windows)))]
    {
        None
    }
}
