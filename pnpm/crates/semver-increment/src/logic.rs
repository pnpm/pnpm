//! The `View` and `Invariant` impls the contracts are stated in.

use crate::ParsedVersion;
use creusot_std::{
    invariant::Invariant,
    macros::logic,
    model::View,
};
use node_semver::Version;
use pnpm_creusot_models::node_semver_model::has_safe_numbers;

impl View for ParsedVersion {
    type ViewTy = Version;
    #[logic(open(crate))]
    fn view(self) -> Version {
        self.0
    }
}

impl Invariant for ParsedVersion {
    #[logic(open)]
    fn invariant(self) -> bool {
        pearlite! { has_safe_numbers(self@) }
    }
}
