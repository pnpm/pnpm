//! Values ranked from the highest to the lowest, such as a packument's
//! versions, and the picks that walk them.
//!
//! A [`Ranking`] holds [`Row`]s, each a value beside the index it had in the
//! list it was ranked from. Rows run from the highest value to the lowest,
//! and rows of equal value run from the lowest index up, so a walk from the
//! first row meets the highest value at its lowest index first.
//!
//! Creusot proves, see `pnpm/VERIFICATION.md`, that no function here panics,
//! and that for every total order of the values and of the indices:
//!
//! - every [`Ranking`] holds its rows in that order;
//! - [`Ranking::new`] holds exactly the rows it is given;
//! - [`Ranking::highest`] returns a row that `accept` admits, and `accept`
//!   rejects every row of a higher value and every row of an equal value at
//!   a lower index;
//! - [`Ranking::lowest`] returns a row that `accept` admits, and `accept`
//!   rejects every row of a lower value and every row of an equal value at a
//!   lower index;
//! - each of the two picks returns `None` only when `accept` rejects every
//!   row;
//! - [`Ranking::find`] and [`Ranking::find_mut`] return the row of an index
//!   and a value exactly when the ranking holds one;
//! - [`Ranking::select`] holds, for each row that `keep` gives a payload,
//!   that row's index and value with that payload, and nothing else;
//! - [`Ranking::update_payloads`] changes no index and no value.
//!
//! What a pick says about `accept` is what `accept` answered, so it names the
//! highest or the lowest admitted row when `accept` answers the same each
//! time it is asked about one row.
//!
//! [`Ranking::new`] sorts with the standard library's `sort`, whose contract
//! `pnpm-creusot-models` states and tests.

#[cfg(creusot)]
pub mod logic;

#[cfg(creusot)]
use creusot_std::{
    logic::{
        OrdLogic,
        ord::PartialOrdLogic,
    },
    macros::{
        ensures,
        invariant,
        requires,
        snapshot,
    },
    model::DeepModel,
    std::ops::{
        FnExt,
        FnOnceExt,
    },
};
#[cfg(creusot)]
use logic::{
    admits,
    rank,
    ranked,
    rejects,
};
#[cfg(creusot)]
use pnpm_creusot_models as _;
use std::{
    borrow::Borrow,
    cmp::Ordering,
};

/// A value with a total order.
#[cfg(not(creusot))]
pub trait Ordered: Ord {}
#[cfg(not(creusot))]
impl<Value: Ord> Ordered for Value {}

/// A value with a total order, and the order of its deep model.
#[cfg(creusot)]
pub trait Ordered: Ord + DeepModel<DeepModelTy: OrdLogic> {}
#[cfg(creusot)]
impl<Value: Ord + DeepModel<DeepModelTy: OrdLogic>> Ordered for Value {}

/// What a ranking of `Value`s can be searched by: a form of the value that
/// [`Borrow`] gives, such as `Version` for a ranking of `&Version`.
#[cfg(not(creusot))]
pub trait Probe<Value>: Ordered {}
#[cfg(not(creusot))]
impl<Value, Searched: Ordered> Probe<Value> for Searched {}

/// What a ranking of `Value`s can be searched by: a form of the value that
/// [`Borrow`] gives, and whose deep model is the value's.
#[cfg(creusot)]
pub trait Probe<Value: DeepModel>: Ord + DeepModel<DeepModelTy = Value::DeepModelTy> {}
#[cfg(creusot)]
impl<Value: DeepModel, Searched: Ord + DeepModel<DeepModelTy = Value::DeepModelTy>> Probe<Value>
    for Searched
{
}

/// A value, the index it had in the list it was ranked from, and a payload
/// that a ranking carries without ranking by it.
#[cfg_attr(not(creusot), derive(Debug))]
pub struct Row<Index, Value, Payload = ()> {
    /// Where the value sat in the list it was ranked from.
    pub index: Index,
    /// What the row is ranked by.
    pub value: Value,
    /// What the row carries.
    pub payload: Payload,
}

/// Rows without a payload compare by rank: the row of the higher value is
/// the lesser, and of two rows of equal value the one at the lower index is
/// the lesser. Sorting rows in ascending order therefore ranks them.
impl<Index: Ordered, Value: Ordered> Ord for Row<Index, Value> {
    #[cfg_attr(creusot, ensures(result == self.deep_model().cmp_log(other.deep_model())))]
    fn cmp(&self, other: &Self) -> Ordering {
        match other.value.cmp(&self.value) {
            Ordering::Equal => self.index.cmp(&other.index),
            unequal => unequal,
        }
    }
}

impl<Index: Ordered, Value: Ordered> PartialOrd for Row<Index, Value> {
    #[cfg_attr(creusot, ensures(result == self.deep_model().partial_cmp_log(other.deep_model())))]
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl<Index: Ordered, Value: Ordered> PartialEq for Row<Index, Value> {
    #[cfg_attr(creusot, ensures(result == (self.deep_model() == other.deep_model())))]
    fn eq(&self, other: &Self) -> bool {
        self.index == other.index && self.value == other.value
    }
}

impl<Index: Ordered, Value: Ordered> Eq for Row<Index, Value> {}

/// Rows from the highest value to the lowest, and rows of equal value from
/// the lowest index up.
#[cfg_attr(not(creusot), derive(Debug))]
pub struct Ranking<Index, Value, Payload = ()> {
    rows: Box<[Row<Index, Value, Payload>]>,
}

impl<Index: Ordered, Value: Ordered> Ranking<Index, Value> {
    /// `rows` in rank order.
    #[cfg_attr(creusot, ensures(result@.permutation_of(rows@)))]
    #[must_use]
    pub fn new(mut rows: Vec<Row<Index, Value>>) -> Self {
        rows.sort();
        Ranking { rows: rows.into_boxed_slice() }
    }
}

impl<Index: Ordered, Value: Ordered, Payload> Ranking<Index, Value, Payload> {
    /// Every row, in rank order.
    #[cfg_attr(creusot, ensures(result@ == self@))]
    #[must_use]
    pub fn rows(&self) -> &[Row<Index, Value, Payload>] {
        &self.rows
    }

    /// The first row in rank order that `accept` admits: the highest value
    /// it admits, at the lowest index it admits that value at.
    #[cfg_attr(creusot, requires(forall<row: &Row<Index, Value, Payload>>
        accept.precondition((row,))))]
    #[cfg_attr(creusot, ensures(match result {
        None => forall<at> 0 <= at && at < self@.len() ==> rejects(accept, self@[at]),
        Some(row) => self@.contains(*row) && admits(accept, *row)
            && forall<at> 0 <= at && at < self@.len()
                && self@[at].deep_model() < row.deep_model() ==> rejects(accept, self@[at]),
    }))]
    pub fn highest(
        &self,
        accept: impl Fn(&Row<Index, Value, Payload>) -> bool,
    ) -> Option<&Row<Index, Value, Payload>> {
        let mut at = 0;
        #[cfg_attr(creusot, invariant(at@ <= self@.len()))]
        #[cfg_attr(creusot, invariant(forall<earlier> 0 <= earlier && earlier < at@
            ==> rejects(accept, self@[earlier])))]
        while at < self.rows.len() {
            let row = &self.rows[at];
            if accept(row) {
                return Some(row);
            }
            at += 1;
        }
        None
    }

    /// The lowest value `accept` admits, at the lowest index it admits that
    /// value at. `accept` may be asked twice about one row.
    #[cfg_attr(creusot, requires(forall<row: &Row<Index, Value, Payload>>
        accept.precondition((row,))))]
    #[cfg_attr(creusot, ensures(match result {
        None => forall<at> 0 <= at && at < self@.len() ==> rejects(accept, self@[at]),
        Some(row) => self@.contains(*row) && admits(accept, *row)
            && forall<at> 0 <= at && at < self@.len()
                && (self@[at].value.deep_model() < row.value.deep_model()
                    || (self@[at].value.deep_model() == row.value.deep_model()
                        && self@[at].index.deep_model() < row.index.deep_model()))
                ==> rejects(accept, self@[at]),
    }))]
    pub fn lowest(
        &self,
        accept: impl Fn(&Row<Index, Value, Payload>) -> bool,
    ) -> Option<&Row<Index, Value, Payload>> {
        let mut end = self.rows.len();
        #[cfg_attr(creusot, invariant(end@ <= self@.len()))]
        #[cfg_attr(creusot, invariant(forall<later> end@ <= later && later < self@.len()
            ==> rejects(accept, self@[later])))]
        loop {
            if end == 0 {
                return None;
            }
            end -= 1;
            if accept(&self.rows[end]) {
                break;
            }
        }
        let lowest_at = end;
        let lowest = &self.rows[lowest_at];
        // Rows of equal value sit together, the lowest index first.
        let mut tie_start = lowest_at;
        #[cfg_attr(creusot, invariant(tie_start@ <= lowest_at@))]
        #[cfg_attr(creusot, invariant(forall<tied> tie_start@ <= tied && tied <= lowest_at@
            ==> self@[tied].value.deep_model() == lowest.value.deep_model()))]
        while tie_start > 0 && self.rows[tie_start - 1].value == lowest.value {
            tie_start -= 1;
        }
        let mut at = tie_start;
        #[cfg_attr(creusot, invariant(tie_start@ <= at@ && at@ <= lowest_at@))]
        #[cfg_attr(creusot, invariant(forall<tied> tie_start@ <= tied && tied < at@
            ==> rejects(accept, self@[tied])))]
        while at < lowest_at {
            let tied = &self.rows[at];
            if accept(tied) {
                return Some(tied);
            }
            at += 1;
        }
        Some(lowest)
    }

    /// The row of `index` and `value`, or `None` when the ranking holds
    /// none.
    #[cfg_attr(creusot, ensures(match result {
        None => forall<at> 0 <= at && at < self@.len()
            ==> self@[at].deep_model() != rank(index.deep_model(), value.deep_model()),
        Some(row) => self@.contains(*row)
            && row.deep_model() == rank(index.deep_model(), value.deep_model()),
    }))]
    pub fn find<Searched>(
        &self,
        index: &Index,
        value: &Searched,
    ) -> Option<&Row<Index, Value, Payload>>
    where
        Value: Borrow<Searched>,
        Searched: Probe<Value>,
    {
        let at = self.rank_of(index, value)?;
        Some(&self.rows[at])
    }

    /// The payload of the row of `index` and `value`, or `None` when the
    /// ranking holds none.
    #[cfg_attr(creusot, ensures(match result {
        None => (^self)@.ext_eq(self@) && forall<at> 0 <= at && at < self@.len()
            ==> self@[at].deep_model() != rank(index.deep_model(), value.deep_model()),
        Some(payload) => exists<at> 0 <= at && at < self@.len()
            && self@[at].deep_model() == rank(index.deep_model(), value.deep_model())
            && *payload == self@[at].payload
            && (^self)@.ext_eq(self@.set(at, Row {
                index: self@[at].index,
                value: self@[at].value,
                payload: ^payload,
            })),
    }))]
    pub fn find_mut<Searched>(&mut self, index: &Index, value: &Searched) -> Option<&mut Payload>
    where
        Value: Borrow<Searched>,
        Searched: Probe<Value>,
    {
        let at = self.rank_of(index, value)?;
        Some(&mut self.rows[at].payload)
    }

    /// Where the row of `index` and `value` sits, or `None` when the ranking
    /// holds none.
    #[cfg_attr(creusot, ensures(match result {
        None => forall<at> 0 <= at && at < self@.len()
            ==> self@[at].deep_model() != rank(index.deep_model(), value.deep_model()),
        Some(at) => at@ < self@.len()
            && self@[at@].deep_model() == rank(index.deep_model(), value.deep_model()),
    }))]
    fn rank_of<Searched>(&self, index: &Index, value: &Searched) -> Option<usize>
    where
        Value: Borrow<Searched>,
        Searched: Probe<Value>,
    {
        let at = self.first_not_before(index, value);
        let row = self.rows.get(at)?;
        (row.index == *index && row.value.borrow() == value).then_some(at)
    }

    /// The first rank whose row does not rank before the row of `index` and
    /// `value`.
    #[cfg_attr(creusot, ensures(result@ <= self@.len()))]
    #[cfg_attr(creusot, ensures(forall<at> 0 <= at && at < result@
        ==> self@[at].deep_model() < rank(index.deep_model(), value.deep_model())))]
    #[cfg_attr(creusot, ensures(forall<at> result@ <= at && at < self@.len()
        ==> !(self@[at].deep_model() < rank(index.deep_model(), value.deep_model()))))]
    fn first_not_before<Searched>(&self, index: &Index, value: &Searched) -> usize
    where
        Value: Borrow<Searched>,
        Searched: Probe<Value>,
    {
        let mut low = 0;
        let mut high = self.rows.len();
        #[cfg_attr(creusot, invariant(low@ <= high@ && high@ <= self@.len()))]
        #[cfg_attr(creusot, invariant(forall<at> 0 <= at && at < low@
            ==> self@[at].deep_model() < rank(index.deep_model(), value.deep_model())))]
        #[cfg_attr(creusot, invariant(forall<at> high@ <= at && at < self@.len()
            ==> !(self@[at].deep_model() < rank(index.deep_model(), value.deep_model()))))]
        while low < high {
            let middle = low + (high - low) / 2;
            if ranks_before(&self.rows[middle], index, value) {
                low = middle + 1;
            } else {
                high = middle;
            }
        }
        low
    }

    /// For each row that `keep` gives a payload, the row's index and value
    /// with that payload, in rank order.
    #[cfg_attr(creusot, requires(forall<row: &Row<Index, Value, Payload>>
        keep.precondition((row,))))]
    #[cfg_attr(creusot, ensures(forall<kept> 0 <= kept && kept < result@.len()
        ==> exists<at> 0 <= at && at < self@.len()
            && result@[kept].index == self@[at].index
            && *result@[kept].value == self@[at].value
            && keep.postcondition((&self@[at],), Some(result@[kept].payload))))]
    #[cfg_attr(creusot, ensures(forall<at> 0 <= at && at < self@.len()
        ==> keep.postcondition((&self@[at],), None)
            || exists<kept> 0 <= kept && kept < result@.len()
                && result@[kept].index == self@[at].index
                && *result@[kept].value == self@[at].value
                && keep.postcondition((&self@[at],), Some(result@[kept].payload))))]
    #[must_use]
    pub fn select<Kept>(
        &self,
        keep: impl Fn(&Row<Index, Value, Payload>) -> Option<Kept>,
    ) -> Ranking<Index, &Value, Kept>
    where
        Index: Copy,
    {
        let mut kept: Vec<Row<Index, &Value, Kept>> = Vec::new();
        let mut at = 0;
        #[cfg_attr(creusot, invariant(at@ <= self@.len()))]
        #[cfg_attr(creusot, invariant(ranked(kept@)))]
        #[cfg_attr(creusot, invariant(forall<done, later> 0 <= done && done < kept@.len()
            && at@ <= later && later < self@.len()
            ==> kept@[done].deep_model() <= self@[later].deep_model()))]
        #[cfg_attr(creusot, invariant(forall<done> 0 <= done && done < kept@.len()
            ==> exists<earlier> 0 <= earlier && earlier < at@
                && kept@[done].index == self@[earlier].index
                && *kept@[done].value == self@[earlier].value
                && keep.postcondition((&self@[earlier],), Some(kept@[done].payload))))]
        #[cfg_attr(creusot, invariant(forall<earlier> 0 <= earlier && earlier < at@
            ==> keep.postcondition((&self@[earlier],), None)
                || exists<done> 0 <= done && done < kept@.len()
                    && kept@[done].index == self@[earlier].index
                    && *kept@[done].value == self@[earlier].value
                    && keep.postcondition((&self@[earlier],), Some(kept@[done].payload))))]
        while at < self.rows.len() {
            let row = &self.rows[at];
            if let Some(payload) = keep(row) {
                kept.push(Row { index: row.index, value: &row.value, payload });
            }
            at += 1;
        }
        Ranking { rows: kept.into_boxed_slice() }
    }

    /// Let `update` change the payload of every row, given the row's value.
    #[cfg_attr(creusot, requires(forall<value: &Value, payload: &mut Payload>
        update.precondition((value, payload))))]
    #[cfg_attr(creusot, ensures((^self)@.len() == self@.len()))]
    #[cfg_attr(creusot, ensures(forall<at> 0 <= at && at < self@.len()
        ==> (^self)@[at].index == self@[at].index && (^self)@[at].value == self@[at].value))]
    pub fn update_payloads(&mut self, update: impl Fn(&Value, &mut Payload)) {
        #[cfg(creusot)]
        let original = snapshot! { *self };
        let mut at = 0;
        #[cfg_attr(creusot, invariant(self@.len() == original@.len()))]
        #[cfg_attr(creusot, invariant(forall<unchanged> 0 <= unchanged && unchanged < self@.len()
            ==> self@[unchanged].index == original@[unchanged].index
                && self@[unchanged].value == original@[unchanged].value))]
        while at < self.rows.len() {
            let row = &mut self.rows[at];
            update(&row.value, &mut row.payload);
            at += 1;
        }
    }
}

/// Whether `row` ranks before the row of `index` and `value`.
#[cfg_attr(creusot, ensures(result == (row.deep_model() < rank(index.deep_model(), value.deep_model()))))]
fn ranks_before<Index, Value, Payload, Searched>(
    row: &Row<Index, Value, Payload>,
    index: &Index,
    value: &Searched,
) -> bool
where
    Index: Ordered,
    Value: Ordered + Borrow<Searched>,
    Searched: Probe<Value>,
{
    match row.value.borrow().cmp(value) {
        Ordering::Greater => true,
        Ordering::Less => false,
        Ordering::Equal => row.index < *index,
    }
}

#[cfg(test)]
mod tests;
