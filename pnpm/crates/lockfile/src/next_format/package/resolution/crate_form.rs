//! The crate resolution as an entry writes it, apart from its integrity.

#![expect(
    clippy::empty_enums,
    reason = "The derived `Deserialize` of an empty struct names its fields with an empty enum."
)]

use serde::{
    Deserialize,
    Serialize,
};

/// [`crate::CrateResolution`] without its integrity, under a key that is not
/// a `crate:` one. A struct, not a unit variant, so that a nested field is
/// rejected rather than dropped.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CrateWithoutIntegrity {}
