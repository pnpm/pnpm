/// Maximum number of bytes the YAML scanner buffers while resolving a key.
/// Keeping this fixed prevents a malformed flow mapping from buffering the
/// whole document.
pub(crate) const YAML_SIMPLE_KEY_MAX_LOOKAHEAD: usize = 1024 * 1024;
