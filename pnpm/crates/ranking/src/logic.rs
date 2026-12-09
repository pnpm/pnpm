//! The rank order the contracts are stated in, and the type invariant of a
//! [`Ranking`].

use crate::{
    Ordered,
    Ranking,
    Row,
};
use creusot_std::{
    invariant::Invariant,
    logic::{
        OrdLogic,
        Seq,
        ord::{
            PartialOrdLogic,
            partial_ord_laws_impl,
        },
    },
    macros::{
        ensures,
        logic,
    },
    model::{
        DeepModel,
        View,
    },
    std::ops::FnExt,
};

/// A row's place in a ranking, in the logic: the deep models of its index
/// and its value. A rank is less than another when its row comes first.
pub struct Rank<IndexModel, ValueModel> {
    /// The deep model of the row's index.
    pub index: IndexModel,
    /// The deep model of the row's value.
    pub value: ValueModel,
}

/// The rank of a row of `index` and `value`.
#[logic(open)]
pub fn rank<IndexModel, ValueModel>(
    index: IndexModel,
    value: ValueModel,
) -> Rank<IndexModel, ValueModel> {
    Rank { index, value }
}

impl<IndexModel: OrdLogic, ValueModel: OrdLogic> PartialOrdLogic for Rank<IndexModel, ValueModel> {
    #[logic(open)]
    fn lt_log(self, other: Self) -> bool {
        pearlite! {
            other.value < self.value || (self.value == other.value && self.index < other.index)
        }
    }

    partial_ord_laws_impl! {}
}

impl<IndexModel: OrdLogic, ValueModel: OrdLogic> OrdLogic for Rank<IndexModel, ValueModel> {
    #[logic(law)]
    #[ensures(self < other || self == other || other < self)]
    fn lt_log_total(self, other: Self) {
        let _ = IndexModel::lt_log_total;
        let _ = ValueModel::lt_log_total;
    }
}

impl<Index: DeepModel, Value: DeepModel, Payload> DeepModel for Row<Index, Value, Payload> {
    type DeepModelTy = Rank<Index::DeepModelTy, Value::DeepModelTy>;

    #[logic(open)]
    fn deep_model(self) -> Self::DeepModelTy {
        pearlite! { rank(self.index.deep_model(), self.value.deep_model()) }
    }
}

/// Whether every row of `rows` ranks no later than every row after it.
#[logic(open)]
pub fn ranked<Index: Ordered, Value: Ordered, Payload>(
    rows: Seq<Row<Index, Value, Payload>>,
) -> bool {
    pearlite! {
        forall<earlier, later> 0 <= earlier && earlier <= later && later < rows.len()
            ==> rows[earlier].deep_model() <= rows[later].deep_model()
    }
}

/// Whether `accept` admits `row`.
#[logic(open, prophetic)]
pub fn admits<Element, Accept: Fn(&Element) -> bool>(accept: Accept, row: Element) -> bool {
    pearlite! { accept.postcondition((&row,), true) }
}

/// Whether `accept` rejects `row`.
#[logic(open, prophetic)]
pub fn rejects<Element, Accept: Fn(&Element) -> bool>(accept: Accept, row: Element) -> bool {
    pearlite! { accept.postcondition((&row,), false) }
}

impl<Index, Value, Payload> View for Ranking<Index, Value, Payload> {
    type ViewTy = Seq<Row<Index, Value, Payload>>;

    #[logic(open(crate))]
    fn view(self) -> Self::ViewTy {
        pearlite! { self.rows@ }
    }
}

impl<Index: Ordered, Value: Ordered, Payload> Invariant for Ranking<Index, Value, Payload> {
    #[logic(open)]
    fn invariant(self) -> bool {
        pearlite! { ranked(self@) }
    }
}
