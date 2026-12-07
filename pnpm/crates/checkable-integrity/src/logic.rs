//! The views and the invariants of [`CheckableIntegrity`] and
//! [`OwnedCheckableIntegrity`].

use crate::{
    CheckableIntegrity,
    OwnedCheckableIntegrity,
};
use creusot_std::{
    invariant::Invariant,
    macros::logic,
    model::View,
};
use pnpm_creusot_models::ssri_model::has_hash;
use ssri::Integrity;

impl View for CheckableIntegrity<'_> {
    type ViewTy = Integrity;
    #[logic(open(crate))]
    fn view(self) -> Integrity {
        pearlite! { *self.0 }
    }
}

impl Invariant for CheckableIntegrity<'_> {
    #[logic(open)]
    fn invariant(self) -> bool {
        pearlite! { has_hash(self@) }
    }
}

impl View for OwnedCheckableIntegrity {
    type ViewTy = Integrity;
    #[logic(open(crate))]
    fn view(self) -> Integrity {
        pearlite! { self.0 }
    }
}

impl Invariant for OwnedCheckableIntegrity {
    #[logic(open)]
    fn invariant(self) -> bool {
        pearlite! { has_hash(self@) }
    }
}
