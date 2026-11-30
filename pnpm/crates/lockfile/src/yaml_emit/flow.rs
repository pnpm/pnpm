//! The next format's layout, in the [syntax](crate::json_document) of a JSON
//! lockfile. It follows the block emitter's: a blank line between the
//! entries of the top-level map and of `projects` and `packages`, and the
//! keys [`is_single_line_map`] and [`is_single_line_key`] name on one line.

use super::{
    is_single_line_key,
    is_single_line_map,
};
use crate::json_document::{
    self,
    Layout,
};
use serde_json::{
    Map,
    Value,
};

struct NextFormat;

impl Layout for NextFormat {
    /// A project or package with a section's name gets no blank lines.
    fn separates_with_blank_lines(&self, level: usize, key: Option<&str>) -> bool {
        level == 0 || level == 1 && matches!(key, Some("projects" | "packages"))
    }

    fn is_one_line_map(&self, level: usize, key: Option<&str>, map: &Map<String, Value>) -> bool {
        level == 3 && is_single_line_map(key, map)
    }

    fn is_one_line_list(&self, level: usize, key: Option<&str>) -> bool {
        level == 3 && key.is_some_and(is_single_line_key)
    }
}

/// Render a sorted next-format document.
pub(super) fn to_string(value: &Value) -> String {
    json_document::to_string(value, &NextFormat)
}
