//! The characters of the fixed parts of a path, and the decimal digits.
//!
//! Each is an array of characters rather than a string literal, because the
//! provers know the characters of an array literal and not those of a string
//! literal.

/// The decimal digits, each at the position of its value.
pub(crate) const DIGITS: [char; 10] = ['0', '1', '2', '3', '4', '5', '6', '7', '8', '9'];

/// The path element every tile path starts with, and the `/` after it.
pub(crate) const TILE: [char; 5] = ['t', 'i', 'l', 'e', '/'];

/// The path element that names entry bundles in place of a level.
pub(crate) const ENTRIES: [char; 7] = ['e', 'n', 't', 'r', 'i', 'e', 's'];

/// The text after the index of a partial tile, before the `/` and the width.
pub(crate) const PARTIAL: [char; 2] = ['.', 'p'];
