use node_semver::{
    Range,
    Version,
};
use pretty_assertions::assert_eq;

use super::{
    PreferenceTable,
    PreferenceWeight,
};
use crate::pick_package_from_meta::tests::versions_listing;

/// Spellings a random listing draws from: four of equal precedence, a
/// prerelease the range leaves out, and one that does not parse.
const LISTED: [&str; 10] = [
    "0.9.0",
    "1.0.0",
    "1.0.0+a",
    "1.0.0+b",
    "v1.0.0",
    "1.0.1",
    "2.0.0-rc.1",
    "2.0.0",
    "2.0.0+z",
    "not-a-version",
];

/// Dist-tag targets no listing holds, each equal in precedence to one of
/// [`LISTED`] except the prerelease, which the range leaves out.
const UNLISTED: [&str; 4] = ["0.9.0+u", "1.0.0+0", "v1.0.1", "3.0.0-rc.1"];

/// One more than the largest weight a random candidate carries.
const WEIGHTS: u64 = 3;

/// A candidate as the reference scan sees it.
struct ScannedCandidate<'spelling> {
    semver: Version,
    spelling: &'spelling str,
    weight: PreferenceWeight,
    listed: bool,
}

/// `highest`, `lowest`, `heaviest` and `weight_of` checked against a scan
/// of every candidate, on random tables dense with versions of equal
/// precedence and equal weight, with unlisted dist-tag targets among them
/// and a random `accept`. The test thereby exercises the walks, their tie
/// rule and the search for a listed version's row beyond the hand-picked
/// cases.
#[test]
fn picks_agree_with_a_scan_of_every_candidate() {
    let range = Range::parse("*").expect("`*` parses");
    let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    for _ in 0..5_000 {
        let listed_mask = next() & ((1 << LISTED.len()) - 1);
        let listed = LISTED
            .iter()
            .enumerate()
            .filter(|(bit, _)| listed_mask & (1 << bit) != 0)
            .map(|(_, spelling)| *spelling)
            .collect::<Vec<_>>();
        let versions = versions_listing(&listed);
        let mut table = PreferenceTable::unweighted(&versions, &range);
        let mut scanned = weigh_listed(&mut table, &listed, &range, &mut next);
        scanned.extend(weigh_unlisted(&mut table, &range, &mut next));
        let rejected_mask = next();
        let context = format!("{listed:?} rejecting {rejected_mask:#012b}");
        assert_table_agrees(&table, &scanned, rejected_mask, &context);
    }
}

/// Give each listed version a random weight, in one addition, and return
/// the versions the range admits as the scan sees them.
fn weigh_listed<'meta>(
    table: &mut PreferenceTable<'meta>,
    listed: &[&'meta str],
    range: &Range,
    next: &mut impl FnMut() -> u64,
) -> Vec<ScannedCandidate<'meta>> {
    let mut scanned = Vec::new();
    for &spelling in listed {
        let weight = PreferenceWeight(next() % WEIGHTS);
        let index = table.versions.index_of(spelling).expect("every spelling is listed");
        table.add_to_listed(index, spelling, weight);
        if let Ok(semver) = Version::parse(spelling)
            && semver.satisfies(range)
        {
            scanned.push(ScannedCandidate { semver, spelling, weight, listed: true });
        }
    }
    scanned
}

/// Give a random subset of [`UNLISTED`] a weight of at least `1`, in two
/// additions so that the second finds the candidate the first pushed, and
/// return the ones the range admits as the scan sees them.
fn weigh_unlisted(
    table: &mut PreferenceTable<'_>,
    range: &Range,
    next: &mut impl FnMut() -> u64,
) -> Vec<ScannedCandidate<'static>> {
    let mut scanned = Vec::new();
    for spelling in UNLISTED {
        let weight = next() % (WEIGHTS + 1);
        if weight == 0 {
            continue;
        }
        table.add_to_unlisted(spelling, range, PreferenceWeight(1));
        table.add_to_unlisted(spelling, range, PreferenceWeight(weight - 1));
        let semver = Version::parse(spelling).expect("every unlisted spelling parses");
        if semver.satisfies(range) {
            let weight = PreferenceWeight(weight);
            scanned.push(ScannedCandidate { semver, spelling, weight, listed: false });
        }
    }
    scanned
}

fn assert_table_agrees(
    table: &PreferenceTable<'_>,
    scanned: &[ScannedCandidate<'_>],
    rejected_mask: u64,
    context: &str,
) {
    for candidate in scanned {
        let spelling = candidate.spelling;
        let weight = table.weight_of(spelling);
        assert_eq!(weight, Some(candidate.weight), "{spelling} in {context}");
    }
    let heaviest = scanned
        .iter()
        .map(|candidate| candidate.weight)
        .max();
    assert_eq!(table.heaviest(), heaviest, "{context}");
    let versions = table.versions;
    for weight in (0..=WEIGHTS).map(PreferenceWeight) {
        let highest = table
            .highest(weight, |index| is_accepted(versions.key(index), rejected_mask))
            .map(|pick| pick.version(versions));
        let lowest = table
            .lowest(weight)
            .map(|pick| pick.version(versions));
        let expected_highest = scanned_highest(scanned, weight, rejected_mask);
        assert_eq!(highest, expected_highest, "{weight:?} in {context}");
        assert_eq!(lowest, scanned_lowest(scanned, weight), "{weight:?} in {context}");
    }
}

/// Whether `accept` admits the listed version `spelling`: one bit of
/// `rejected_mask` per spelling of [`LISTED`] rejects it.
fn is_accepted(spelling: &str, rejected_mask: u64) -> bool {
    let bit = LISTED
        .iter()
        .position(|listed| *listed == spelling)
        .expect("every listed key is one of the spellings");
    rejected_mask & (1 << bit) == 0
}

/// The highest admitted candidate of `weight`, or among equal versions the
/// lexically first. A candidate the packument does not list is always
/// admitted.
fn scanned_highest<'spelling>(
    scanned: &[ScannedCandidate<'spelling>],
    weight: PreferenceWeight,
    rejected_mask: u64,
) -> Option<&'spelling str> {
    scanned
        .iter()
        .filter(|candidate| candidate.weight == weight)
        .filter(|candidate| !candidate.listed || is_accepted(candidate.spelling, rejected_mask))
        .max_by(|left, right| {
            left.semver
                .cmp(&right.semver)
                .then_with(|| right.spelling.cmp(left.spelling))
        })
        .map(|candidate| candidate.spelling)
}

/// The lowest candidate of `weight`, or among equal versions the lexically
/// first.
fn scanned_lowest<'spelling>(
    scanned: &[ScannedCandidate<'spelling>],
    weight: PreferenceWeight,
) -> Option<&'spelling str> {
    scanned
        .iter()
        .filter(|candidate| candidate.weight == weight)
        .min_by(|left, right| {
            left.semver
                .cmp(&right.semver)
                .then_with(|| left.spelling.cmp(right.spelling))
        })
        .map(|candidate| candidate.spelling)
}
