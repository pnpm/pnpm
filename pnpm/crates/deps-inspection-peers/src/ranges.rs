use pnpm_intervals::{
    Bound,
    intersect_intervals,
    is_valid_interval,
    max_lower,
    merge_overlapping_intervals,
    min_upper,
};
use pnpm_semver_increment::ParsedVersion;

use super::{
    Version,
    fmt,
};

pub(super) type Interval = pnpm_intervals::Interval<Version>;

/// The bound as a user reads it, without the trailing `-0`.
///
/// For a bound [`derived_upper`] built, the suffix is an implementation
/// detail of prerelease matching. For one the user wrote out it is not,
/// but pnpm drops it too (`semver-range-intersect` renders
/// `intersect("<2.0.0-0", ">=1.0.0")` as `>=1.0.0 <2.0.0`), so telling
/// the two apart here would diverge rather than converge. Only the
/// rendering loses it: matching compares the parsed version, where the
/// suffix still excludes every prerelease of that release.
fn without_derived_suffix(version: &Version) -> String {
    if version.pre_release == [node_semver::Identifier::Numeric(0)] {
        format!("{}.{}.{}", version.major, version.minor, version.patch)
    } else {
        version.to_string()
    }
}

/// An interval written as a semver range.
struct RangeText<'interval>(&'interval Interval);

impl fmt::Display for RangeText<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let interval = self.0;
        let upper = match &interval.upper {
            Bound::Inclusive(version) | Bound::Exclusive(version) => {
                without_derived_suffix(version)
            }
            Bound::Unbounded => String::new(),
        };
        match (&interval.lower, &interval.upper) {
            (Bound::Unbounded, Bound::Unbounded) => write!(formatter, "*"),
            (Bound::Inclusive(version_lower), Bound::Unbounded) => {
                write!(formatter, ">={version_lower}")
            }
            (Bound::Exclusive(version_lower), Bound::Unbounded) => {
                write!(formatter, ">{version_lower}")
            }
            (Bound::Unbounded, Bound::Inclusive(_)) => write!(formatter, "<={upper}"),
            (Bound::Unbounded, Bound::Exclusive(_)) => write!(formatter, "<{upper}"),
            (Bound::Inclusive(version_lower), Bound::Inclusive(version_upper)) => {
                if version_lower == version_upper {
                    write!(formatter, "{version_lower}")
                } else {
                    write!(formatter, ">={version_lower} <={upper}")
                }
            }
            (Bound::Inclusive(version_lower), Bound::Exclusive(_)) => {
                write!(formatter, ">={version_lower} <{upper}")
            }
            (Bound::Exclusive(version_lower), Bound::Inclusive(_)) => {
                write!(formatter, ">{version_lower} <={upper}")
            }
            (Bound::Exclusive(version_lower), Bound::Exclusive(_)) => {
                write!(formatter, ">{version_lower} <{upper}")
            }
        }
    }
}

/// Pad a partial version to `major.minor.patch`, reading the `x`, `X` and
/// `*` placeholders as zero. Anything else non-numeric is left untouched for
/// the caller's parser to reject; content past the patch component (a
/// prerelease or build tag) is carried through.
pub(super) fn normalize_version_str(version_raw: &str) -> String {
    let version_raw = version_raw.trim();
    let version_parts: Vec<&str> = version_raw.split('.').collect();
    let numeric: Vec<String> = version_parts
        .iter()
        .take(3)
        .map(|part| part.replace(['x', 'X', '*'], "0"))
        .collect();
    if !numeric
        .iter()
        .map(|part| part.chars())
        .all(|mut chars| chars.all(|character| character.is_ascii_digit()))
    {
        return version_raw.to_string();
    }
    let mut padded = numeric;
    padded.resize(3, "0".to_string());
    let rest = version_parts
        .get(3..)
        .unwrap_or_default();
    padded
        .iter()
        .map(String::as_str)
        .chain(rest.iter().copied())
        .collect::<Vec<_>>()
        .join(".")
}

/// How many of `major.minor.patch` a range's version actually pins.
/// `1` and `1.x` pin one, `1.2` pins two, `1.2.3` pins three. npm's
/// comparators widen to the next unpinned level (`~1` reaches `2.0.0`,
/// not `1.1.0`) so the count has to survive the padding
/// [`normalize_version_str`] applies.
fn version_specificity(version_raw: &str) -> usize {
    let mut specificity = 0;
    for part in version_raw.trim().split('.') {
        let head = part
            .split(['-', '+'])
            .next()
            .unwrap_or(part);
        if head.is_empty()
            || head
                .chars()
                .all(|character| matches!(character, 'x' | 'X' | '*'))
        {
            break;
        }
        specificity += 1;
        if specificity == 3 {
            break;
        }
    }
    specificity
}

/// An upper bound npm derived rather than the user writing it out:
/// `^1.2.3` desugars to `<2.0.0-0`, not `<2.0.0`, so that no prerelease
/// of 2.0.0 slips in. A bound the user spelled in full (`<2.0.0`) keeps
/// its plain form and does admit `2.0.0-rc.1`. The suffix is dropped
/// again when the interval is rendered; see [`RangeText`].
fn derived_upper(version: Version) -> Version {
    Version { pre_release: vec![node_semver::Identifier::Numeric(0)], ..version }
}

/// The exclusive upper bound of the level `specificity` leaves
/// unpinned: the next major for a bare major, the next minor for
/// `major.minor`.
fn next_unpinned(version: &ParsedVersion, specificity: usize) -> Version {
    let next = if specificity >= 2 { version.next_minor() } else { version.next_major() };
    derived_upper(next)
}

fn parse_comparator(comparator: &str) -> Option<Interval> {
    let comparator = comparator.trim();
    if comparator == "*" || comparator.is_empty() {
        return Some(Interval { lower: Bound::Unbounded, upper: Bound::Unbounded });
    }

    let (operator, version_str) = split_operator(comparator);
    let specificity = version_specificity(version_str);
    // Nothing is pinned (`x`, `~x`, `^*`): every comparator over it
    // admits every version.
    if specificity == 0 {
        return Some(Interval { lower: Bound::Unbounded, upper: Bound::Unbounded });
    }
    let version = ParsedVersion::parse(&normalize_version_str(version_str)).ok()?;

    comparator_interval(operator, version, specificity)
}

fn comparator_interval(
    operator: &str,
    version: ParsedVersion,
    specificity: usize,
) -> Option<Interval> {
    let (lower, upper) = match operator {
        "=" if specificity == 3 => {
            let version = version.into_version();
            (Bound::Inclusive(version.clone()), Bound::Inclusive(version))
        }
        // A partial bare version is npm's implicit range: `1.2` is
        // every 1.2.x, not the single version 1.2.0.
        "=" | "~" => {
            let upper = next_unpinned(&version, specificity);
            (Bound::Inclusive(version.into_version()), Bound::Exclusive(upper))
        }
        "=>" => (Bound::Inclusive(version.into_version()), Bound::Unbounded),
        ">" if specificity == 3 => (Bound::Exclusive(version.into_version()), Bound::Unbounded),
        // `>1.2` excludes all of 1.2.x, so it starts at 1.3.0.
        ">" => (Bound::Inclusive(next_unpinned(&version, specificity)), Bound::Unbounded),
        "<=" if specificity == 3 => (Bound::Unbounded, Bound::Inclusive(version.into_version())),
        // `<=1.2` admits all of 1.2.x.
        "<=" => (Bound::Unbounded, Bound::Exclusive(next_unpinned(&version, specificity))),
        "<" if specificity == 3 => (Bound::Unbounded, Bound::Exclusive(version.into_version())),
        // `<1.2` excludes all of 1.2.x, prereleases included.
        "<" => (Bound::Unbounded, Bound::Exclusive(derived_upper(version.into_version()))),
        "^" => {
            let upper = caret_upper(&version, specificity);
            (Bound::Inclusive(version.into_version()), Bound::Exclusive(upper))
        }
        _ => return None,
    };
    Some(Interval { lower, upper })
}

/// The comparator's operator and the version text after it. A version with
/// no operator is npm's implicit `=`.
fn split_operator(comparator: &str) -> (&str, &str) {
    for (prefix, operator) in [
        (">=", "=>"),
        (">", ">"),
        ("<=", "<="),
        ("<", "<"),
        ("^", "^"),
        ("~", "~"),
        ("=", "="),
    ] {
        if let Some(rest) = comparator.strip_prefix(prefix) {
            return (operator, rest);
        }
    }
    ("=", comparator)
}

/// Whether a whitespace-separated token is a comparator operator waiting for
/// its version, as in npm's `>= 1.2.3`.
fn is_bare_operator(token: &str) -> bool {
    matches!(token, ">=" | ">" | "<=" | "<" | "^" | "~" | "=" | "=>")
}

/// The exclusive upper bound of `^`: the next level up from the leftmost
/// non-zero component, or from the level the range leaves unpinned.
fn caret_upper(version: &ParsedVersion, specificity: usize) -> Version {
    let numbers = version.version();
    let upper = if specificity == 1 || numbers.major > 0 {
        version.next_major()
    } else if specificity == 2 || numbers.minor > 0 {
        version.next_minor()
    } else {
        version.next_patch()
    };
    derived_upper(upper)
}

pub(super) fn preprocess_hyphen_ranges(range: &str) -> String {
    let mut parts = Vec::new();
    for part in range.split("||") {
        let part = part.trim();
        if let Some((start, end)) = part.split_once(" - ") {
            parts.push(format!(">={} <={}", start.trim(), end.trim()));
        } else {
            parts.push(part.to_string());
        }
    }
    parts.join(" || ")
}

pub(super) fn parse_range_to_intervals(range: &str) -> Option<Vec<Interval>> {
    let mut intervals = Vec::new();
    for part in range
        .split("||")
        .map(str::trim)
        .filter(|part| !part.is_empty())
    {
        let part_interval = parse_comparator_set(part)?;
        if is_valid_interval(&part_interval.lower, &part_interval.upper) {
            intervals.push(part_interval);
        }
    }
    if intervals.is_empty() { None } else { Some(intervals) }
}

/// Intersect the space-separated comparators of one `||` alternative. An
/// empty intersection is reported as the empty interval, which the caller
/// then drops.
fn parse_comparator_set(part: &str) -> Option<Interval> {
    let mut interval = Interval { lower: Bound::Unbounded, upper: Bound::Unbounded };
    let mut tokens = part.split_whitespace().peekable();
    while let Some(token) = tokens.next() {
        let attached = if is_bare_operator(token) {
            tokens.next().map(|version| format!("{token}{version}"))
        } else {
            None
        };
        let comparator = attached.as_deref().unwrap_or(token);
        let comparator_interval = parse_comparator(comparator)?;
        let lower = max_lower(&interval.lower, &comparator_interval.lower).clone();
        let upper = min_upper(&interval.upper, &comparator_interval.upper).clone();
        if !is_valid_interval(&lower, &upper) {
            let zero = Version::parse("0.0.0").expect("0.0.0 is a valid version");
            return Some(Interval {
                lower: Bound::Inclusive(zero.clone()),
                upper: Bound::Exclusive(zero),
            });
        }
        interval = Interval { lower, upper };
    }
    Some(interval)
}

/// [`intersect_intervals`], with each part as an owned [`Interval`].
fn intersect(left: &[Interval], right: &[Interval]) -> Vec<Interval> {
    intersect_intervals(left, right)
        .into_iter()
        .map(|(lower, upper)| Interval { lower: lower.clone(), upper: upper.clone() })
        .collect()
}

pub(super) fn intersect_multiple_ranges(version_ranges: &[String]) -> Option<String> {
    if version_ranges.is_empty() {
        return Some("*".to_string());
    }
    // A union straight from a range can list overlapping alternatives, and
    // pairing every alternative of one with every alternative of the next
    // grows with their product on each step. `semver-range-intersect`
    // merges overlapping alternatives upstream as well.
    let mut current_intervals = merge_overlapping_intervals(parse_range_to_intervals(
        &preprocess_hyphen_ranges(&version_ranges[0]),
    )?);
    for range in &version_ranges[1..] {
        let next_intervals = merge_overlapping_intervals(parse_range_to_intervals(
            &preprocess_hyphen_ranges(range),
        )?);
        current_intervals = intersect(&current_intervals, &next_intervals);
        if current_intervals.is_empty() {
            return None;
        }
    }
    Some(
        current_intervals
            .iter()
            .map(RangeText)
            .map(|text| text.to_string())
            .collect::<Vec<_>>()
            .join(" || "),
    )
}
