use super::{
    LocalSpec,
    bare_path_is_unambiguous,
    is_tarball_filename,
};
use std::path::Path;

impl LocalSpec {
    /// Parse a specifier that links a directory in place rather than copying
    /// it: `link:`, or a bare directory path, which the local resolver links
    /// unless the dependency is injected. Returns `None` for a `file:` or
    /// `workspace:` specifier, a tarball, and every non-local shape.
    #[must_use]
    pub fn parse_linked_directory(specifier: &str, base_dir: &Path) -> Option<Self> {
        if specifier.starts_with("link:") {
            return Self::parse(specifier, base_dir);
        }
        (bare_path_is_unambiguous(specifier) && !is_tarball_filename(specifier))
            .then(|| Self::parse_filesystem(specifier, base_dir))
            .flatten()
    }
}
