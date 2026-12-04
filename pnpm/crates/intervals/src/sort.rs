//! Sorting a union by lower bound. Creusot has no contract for `sort_by`, so
//! this is a merge sort it proves.

use crate::{
    Interval,
    Ordered,
    compare_lower,
};
#[cfg(creusot)]
use crate::{
    lemmas,
    logic::{
        holds,
        in_union,
        lower_cmp,
        sorted_by_lower,
    },
};
#[cfg(creusot)]
use creusot_std::{
    logic::Int,
    macros::{
        ensures,
        invariant,
        proof_assert,
        requires,
        snapshot,
    },
};
use std::{
    cmp::Ordering,
    collections::VecDeque,
};

/// `intervals` in a deque, in the same order.
#[cfg_attr(creusot, ensures(forall<value: Value::DeepModelTy>
    in_union(result@, value) == in_union(intervals@, value)))]
pub(crate) fn into_deque<Value: Ordered>(
    mut intervals: Vec<Interval<Value>>,
) -> VecDeque<Interval<Value>> {
    #[cfg(creusot)]
    let original = snapshot! { intervals };
    let mut deque: VecDeque<Interval<Value>> = VecDeque::with_capacity(intervals.len());
    #[cfg_attr(creusot, invariant(forall<value: Value::DeepModelTy>
        (in_union(intervals@, value) || in_union(deque@, value)) == in_union(original@, value)))]
    while let Some(interval) = intervals.pop() {
        #[cfg(creusot)]
        proof_assert! {
            lemmas::snoc_union(intervals@, interval);
            lemmas::cons_union(deque@, interval);
            true
        };
        deque.push_front(interval);
    }
    deque
}

/// `intervals` sorted by lower bound. Intervals with equal lower bounds keep
/// their order.
#[cfg_attr(creusot, ensures(forall<value: Value::DeepModelTy>
    in_union(result@, value) == in_union(intervals@, value)))]
#[cfg_attr(creusot, ensures(sorted_by_lower(result@)))]
pub(crate) fn sort_by_lower<Value: Ordered>(
    mut intervals: VecDeque<Interval<Value>>,
) -> VecDeque<Interval<Value>> {
    if intervals.len() < 2 {
        return intervals;
    }
    #[cfg(creusot)]
    let original = snapshot! { intervals };
    let half = intervals.len() / 2;
    let mut front: VecDeque<Interval<Value>> = VecDeque::with_capacity(half);
    #[cfg_attr(creusot, invariant(forall<value: Value::DeepModelTy>
        (in_union(front@, value) || in_union(intervals@, value)) == in_union(original@, value)))]
    while front.len() < half {
        #[cfg(creusot)]
        let unsplit = snapshot! { intervals };
        let Some(interval) = intervals.pop_front() else {
            break;
        };
        #[cfg(creusot)]
        proof_assert! {
            lemmas::front_union(unsplit@);
            lemmas::snoc_union(front@, interval);
            true
        };
        front.push_back(interval);
    }
    merge_sorted(sort_by_lower(front), sort_by_lower(intervals))
}

/// The intervals of `left` and `right`, sorted by lower bound. An interval of
/// `left` comes before one of `right` with an equal lower bound.
#[cfg_attr(creusot, requires(sorted_by_lower(left@) && sorted_by_lower(right@)))]
#[cfg_attr(creusot, ensures(forall<value: Value::DeepModelTy>
    in_union(result@, value) == (in_union(left@, value) || in_union(right@, value))))]
#[cfg_attr(creusot, ensures(sorted_by_lower(result@)))]
fn merge_sorted<Value: Ordered>(
    mut left: VecDeque<Interval<Value>>,
    mut right: VecDeque<Interval<Value>>,
) -> VecDeque<Interval<Value>> {
    #[cfg(creusot)]
    let (original_left, original_right) = (snapshot! { left }, snapshot! { right });
    let mut sorted: VecDeque<Interval<Value>> = VecDeque::new();
    #[cfg_attr(creusot, invariant(forall<value: Value::DeepModelTy>
        (in_union(sorted@, value) || in_union(left@, value) || in_union(right@, value))
            == (in_union(original_left@, value) || in_union(original_right@, value))))]
    #[cfg_attr(creusot, invariant(sorted_by_lower(sorted@)))]
    #[cfg_attr(creusot, invariant(sorted_by_lower(left@) && sorted_by_lower(right@)))]
    #[cfg_attr(creusot, invariant(forall<done: Int, next: Int> 0 <= done && done < sorted@.len()
        && 0 <= next && next < left@.len()
        ==> lower_cmp(sorted@[done].lower, left@[next].lower) != Ordering::Greater))]
    #[cfg_attr(creusot, invariant(forall<done: Int, next: Int> 0 <= done && done < sorted@.len()
        && 0 <= next && next < right@.len()
        ==> lower_cmp(sorted@[done].lower, right@[next].lower) != Ordering::Greater))]
    while let Some(interval) = pop_lowest(&mut left, &mut right) {
        #[cfg(creusot)]
        proof_assert! {
            lemmas::snoc_union(sorted@, interval);
            true
        };
        sorted.push_back(interval);
    }
    sorted
}

/// Take the interval with the lowest lower bound off the front of `left` or
/// `right`, `left`'s on a tie.
#[cfg_attr(creusot, requires(sorted_by_lower(left@) && sorted_by_lower(right@)))]
#[cfg_attr(creusot, ensures(match result {
    None => left@.len() == 0 && right@.len() == 0,
    Some(interval) => ((left@.len() > 0 && interval == left@[0]
            && (^left)@ == left@.subsequence(1, left@.len()) && (^right)@ == right@)
        || (right@.len() > 0 && interval == right@[0]
            && (^right)@ == right@.subsequence(1, right@.len()) && (^left)@ == left@))
        && (forall<value: Value::DeepModelTy> (in_union(left@, value) || in_union(right@, value))
            == (holds(interval, value) || in_union((^left)@, value) || in_union((^right)@, value)))
        && (forall<next: Int> 0 <= next && next < (^left)@.len()
            ==> lower_cmp(interval.lower, (^left)@[next].lower) != Ordering::Greater)
        && (forall<next: Int> 0 <= next && next < (^right)@.len()
            ==> lower_cmp(interval.lower, (^right)@[next].lower) != Ordering::Greater),
}))]
fn pop_lowest<Value: Ordered>(
    left: &mut VecDeque<Interval<Value>>,
    right: &mut VecDeque<Interval<Value>>,
) -> Option<Interval<Value>> {
    let from_left = right.is_empty()
        || (!left.is_empty()
            && compare_lower(&left[0].lower, &right[0].lower) != Ordering::Greater);
    #[cfg(creusot)]
    let (before_left, before_right) = (snapshot! { *left }, snapshot! { *right });
    let lowest = if from_left { left.pop_front() } else { right.pop_front() };
    #[cfg(creusot)]
    proof_assert! {
        match lowest {
            None => true,
            Some(interval) => {
                if from_left {
                    lemmas::front_union(before_left@);
                    if right@.len() > 0 {
                        lemmas::lower_transitive_all(interval.lower, right@, 0)
                    }
                } else {
                    lemmas::front_union(before_right@);
                    if left@.len() > 0 {
                        lemmas::flip(left@[0].lower, interval.lower);
                        lemmas::lower_transitive_all(interval.lower, left@, 0)
                    }
                };
                true
            }
        }
    };
    lowest
}
