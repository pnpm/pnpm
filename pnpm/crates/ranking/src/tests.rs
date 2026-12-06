use crate::{
    Ranking,
    Row,
};
use pretty_assertions::assert_eq;

/// Values a random row draws from. Few, so that most rankings hold rows of
/// equal value.
const VALUES: u64 = 4;

/// A generator of reproducible pseudo-random numbers.
fn xorshift(mut state: u64) -> impl FnMut() -> u64 {
    move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    }
}

/// Rows at the indices `0..count`, in index order, each of a random value.
fn random_rows(count: usize, next: &mut impl FnMut() -> u64) -> Vec<Row<usize, u64>> {
    (0..count)
        .map(|index| Row { index, value: next() % VALUES, payload: () })
        .collect()
}

fn keys<Payload>(rows: &[Row<usize, u64, Payload>]) -> Vec<(usize, u64)> {
    rows.iter()
        .map(|row| (row.index, row.value))
        .collect()
}

/// The highest admitted row of a scan over every row, or among rows of equal
/// value the one at the lowest index.
fn scanned_highest(rows: &[Row<usize, u64>], admitted: impl Fn(usize) -> bool) -> Option<usize> {
    rows.iter()
        .filter(|row| admitted(row.index))
        .max_by(|left, right| {
            left.value
                .cmp(&right.value)
                .then_with(|| right.index.cmp(&left.index))
        })
        .map(|row| row.index)
}

/// The lowest admitted row of a scan over every row, or among rows of equal
/// value the one at the lowest index.
fn scanned_lowest(rows: &[Row<usize, u64>], admitted: impl Fn(usize) -> bool) -> Option<usize> {
    rows.iter()
        .filter(|row| admitted(row.index))
        .min_by(|left, right| {
            left.value
                .cmp(&right.value)
                .then_with(|| left.index.cmp(&right.index))
        })
        .map(|row| row.index)
}

/// A ranking runs from the highest value to the lowest, rows of equal value
/// from the lowest index up, and holds every row it was given.
#[test]
fn new_ranks_every_row() {
    let mut next = xorshift(0x9E37_79B9_7F4A_7C15);
    for count in 0..40 {
        let rows = random_rows(count, &mut next);
        let mut expected = keys(&rows);
        expected.sort_by(|left, right| {
            right.1
                .cmp(&left.1)
                .then_with(|| left.0.cmp(&right.0))
        });
        let ranking = Ranking::new(rows);
        assert_eq!(keys(ranking.rows()), expected);
    }
}

/// `highest` and `lowest` pick what a scan over every row picks, for a random
/// `accept`.
#[test]
fn picks_agree_with_a_scan_of_every_row() {
    let mut next = xorshift(0x2545_F491_4F6C_DD1D);
    for round in 0..2_000 {
        let rows = random_rows(round % 24, &mut next);
        let rejected_mask = next();
        let admitted = |index: usize| rejected_mask & (1 << index) == 0;
        let expected_highest = scanned_highest(&rows, admitted);
        let expected_lowest = scanned_lowest(&rows, admitted);
        let ranking = Ranking::new(rows);
        let highest = ranking.highest(|row| admitted(row.index)).map(|row| row.index);
        let lowest = ranking.lowest(|row| admitted(row.index)).map(|row| row.index);
        assert_eq!(highest, expected_highest, "round {round}");
        assert_eq!(lowest, expected_lowest, "round {round}");
    }
}

/// Assert that `find` and `find_mut` reach the row of `key`'s index and
/// value exactly when `held` lists `key`.
fn assert_found_exactly_when_held(
    ranking: &mut Ranking<usize, &u64, usize>,
    held: &[(usize, u64)],
    key: (usize, u64),
) {
    let (index, value) = key;
    let is_held = held.contains(&key);
    assert_eq!(
        ranking
            .find(&index, &value)
            .map(|row| (row.index, *row.value)),
        is_held.then_some(key),
    );
    assert_eq!(ranking.find_mut(&index, &value).map(|payload| *payload), is_held.then_some(index));
}

/// `find` and `find_mut` reach the row of every index and value the ranking
/// holds, and no other.
#[test]
fn find_reaches_exactly_the_rows_held() {
    let mut next = xorshift(0x0123_4567_89AB_CDEF);
    for count in 0..24 {
        let rows = random_rows(count, &mut next);
        let held = keys(&rows);
        let ranking = Ranking::new(rows);
        let mut ranking = ranking.select(|row| Some(row.index));
        for index in 0..=count {
            for value in 0..=VALUES {
                assert_found_exactly_when_held(&mut ranking, &held, (index, value));
            }
        }
    }
}

/// `select` keeps the rows `keep` gives a payload, in rank order, and
/// `update_payloads` changes their payloads alone.
#[test]
fn select_and_update_payloads_keep_rank_order() {
    let mut next = xorshift(0xDEAD_BEEF_CAFE_F00D);
    for count in 0..24 {
        let rows = random_rows(count, &mut next);
        let kept_mask = next();
        let ranking = Ranking::new(rows);
        let expected = ranking
            .rows()
            .iter()
            .filter(|row| kept_mask & (1 << row.index) != 0)
            .map(|row| (row.index, row.value, row.value * 10))
            .collect::<Vec<_>>();
        let mut selected =
            ranking.select(|row| (kept_mask & (1 << row.index) != 0).then_some(row.value));
        selected.update_payloads(|value, payload| *payload = *value * 10);
        let actual = selected
            .rows()
            .iter()
            .map(|row| (row.index, *row.value, row.payload))
            .collect::<Vec<_>>();
        assert_eq!(actual, expected);
    }
}
