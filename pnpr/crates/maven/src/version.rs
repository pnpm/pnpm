use std::cmp::Ordering;

/// Orders Maven version strings using Maven `ComparableVersion` rules.
#[must_use]
pub fn compare_maven_versions(left: &str, right: &str) -> Ordering {
    let left_items = parse_version_items(left);
    let right_items = parse_version_items(right);
    compare_item_lists(&left_items, &right_items).then_with(|| left.cmp(right))
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum VersionItem {
    /// Leading zeros are stripped so empty strings represent zero across arbitrary digit lengths.
    Int(String),
    Qualifier(QualifierRank),
    List(Vec<Self>),
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum QualifierRank {
    Alpha,
    Beta,
    Milestone,
    Rc,
    Snapshot,
    Release,
    Sp,
    Custom(String),
}

struct VersionParser {
    stack: Vec<Vec<VersionItem>>,
    start: usize,
    is_digit: bool,
}

impl VersionParser {
    fn feed(&mut self, version: &str, idx: usize, byte: u8) {
        if byte == b'.' || byte == b'-' {
            let boundary = if byte == b'-' {
                SegmentBoundary::StartSublist
            } else {
                SegmentBoundary::SameList
            };
            self.flush(&version[self.start..idx], TokenKind::plain(self.is_digit), boundary);
            self.start = idx + 1;
            return;
        }
        let next_digit = byte.is_ascii_digit();
        if self.is_digit != next_digit && idx > self.start {
            let kind = TokenKind::transition(self.is_digit, next_digit);
            self.flush(&version[self.start..idx], kind, SegmentBoundary::StartSublist);
            self.start = idx;
        }
        self.is_digit = next_digit;
    }

    fn flush(&mut self, token: &str, kind: TokenKind, boundary: SegmentBoundary) {
        push_token(&mut self.stack, token, kind);
        match boundary {
            SegmentBoundary::SameList => {}
            SegmentBoundary::StartSublist => self.stack.push(Vec::new()),
        }
    }
}

#[derive(Clone, Copy)]
enum SegmentBoundary {
    SameList,
    StartSublist,
}

#[derive(Clone, Copy)]
enum TokenKind {
    Integer,
    QualifierBeforeDigit,
    Qualifier,
}

impl TokenKind {
    const fn plain(is_digit: bool) -> Self {
        if is_digit { Self::Integer } else { Self::Qualifier }
    }

    const fn transition(is_digit: bool, next_digit: bool) -> Self {
        match (is_digit, next_digit) {
            (true, _) => Self::Integer,
            (false, true) => Self::QualifierBeforeDigit,
            (false, false) => Self::Qualifier,
        }
    }
}

fn parse_version_items(version: &str) -> Vec<VersionItem> {
    let mut parser = VersionParser { stack: vec![Vec::new()], start: 0, is_digit: false };
    for (idx, &byte) in version.as_bytes().iter().enumerate() {
        parser.feed(version, idx, byte);
    }
    if parser.start < version.len() {
        parser.flush(
            &version[parser.start..],
            TokenKind::plain(parser.is_digit),
            SegmentBoundary::SameList,
        );
    }
    unwind_version_stack(parser.stack)
}

fn push_token(stack: &mut [Vec<VersionItem>], token: &str, kind: TokenKind) {
    let list = stack.last_mut().expect("version stack is never empty");
    if token.is_empty() {
        list.push(VersionItem::Int(String::new()));
        return;
    }
    match kind {
        TokenKind::Integer => {
            list.push(VersionItem::Int(token.trim_start_matches('0').to_owned()));
        }
        TokenKind::QualifierBeforeDigit | TokenKind::Qualifier => {
            let lowered = token.to_ascii_lowercase();
            list.push(VersionItem::Qualifier(parse_qualifier(&lowered, kind)));
        }
    }
}

fn parse_qualifier(lowered: &str, kind: TokenKind) -> QualifierRank {
    let followed_by_digit = match kind {
        TokenKind::QualifierBeforeDigit => true,
        TokenKind::Integer | TokenKind::Qualifier => false,
    };
    match lowered {
        "alpha" => QualifierRank::Alpha,
        "beta" => QualifierRank::Beta,
        "milestone" => QualifierRank::Milestone,
        "a" if followed_by_digit => QualifierRank::Alpha,
        "b" if followed_by_digit => QualifierRank::Beta,
        "m" if followed_by_digit => QualifierRank::Milestone,
        "rc" | "cr" => QualifierRank::Rc,
        "snapshot" => QualifierRank::Snapshot,
        "" | "ga" | "final" | "release" => QualifierRank::Release,
        "sp" => QualifierRank::Sp,
        other => QualifierRank::Custom(other.to_owned()),
    }
}

fn unwind_version_stack(mut stack: Vec<Vec<VersionItem>>) -> Vec<VersionItem> {
    while stack.len() > 1 {
        let mut child = stack.pop().expect("len > 1");
        normalize_items(&mut child);
        stack
            .last_mut()
            .expect("parent exists")
            .push(VersionItem::List(child));
    }
    let mut root = stack.pop().expect("root exists");
    normalize_items(&mut root);
    root
}

fn normalize_items(items: &mut Vec<VersionItem>) {
    let mut idx = items.len();
    while idx > 0 {
        idx -= 1;
        let is_null = match &items[idx] {
            VersionItem::Int(digits) => digits.is_empty(),
            VersionItem::Qualifier(QualifierRank::Release) => true,
            VersionItem::Qualifier(_) => false,
            VersionItem::List(children) => children.is_empty(),
        };
        if is_null {
            items.remove(idx);
        } else if !matches!(items[idx], VersionItem::List(_)) {
            break;
        }
    }
}

// Leading zeros not followed by a positive integer compare neutrally against qualifiers
// and sublists so `1.0.alpha.1 < 1.0 < 1-sp` remains a strict total order.
fn compare_item_lists(left: &[VersionItem], right: &[VersionItem]) -> Ordering {
    for idx in 0..left.len().max(right.len()) {
        let ord = match (left.get(idx), right.get(idx)) {
            (
                Some(VersionItem::Int(digits)),
                Some(rhs @ (VersionItem::Qualifier(_) | VersionItem::List(_))),
            ) if digits.is_empty() && !starts_with_positive_int(&left[idx..]) => {
                compare_item_to_null(rhs).reverse()
            }
            (
                Some(lhs @ (VersionItem::Qualifier(_) | VersionItem::List(_))),
                Some(VersionItem::Int(digits)),
            ) if digits.is_empty() && !starts_with_positive_int(&right[idx..]) => {
                compare_item_to_null(lhs)
            }
            (Some(lhs), Some(rhs)) => compare_version_items(lhs, rhs),
            (Some(lhs), None) => compare_item_to_null(lhs),
            (None, Some(rhs)) => compare_item_to_null(rhs).reverse(),
            (None, None) => Ordering::Equal,
        };
        if ord != Ordering::Equal {
            return ord;
        }
    }
    Ordering::Equal
}

fn starts_with_positive_int(items: &[VersionItem]) -> bool {
    for item in items {
        match item {
            VersionItem::Int(digits) if digits.is_empty() => {}
            VersionItem::Int(_) => return true,
            VersionItem::Qualifier(_) | VersionItem::List(_) => return false,
        }
    }
    false
}

fn compare_item_to_null(item: &VersionItem) -> Ordering {
    match item {
        VersionItem::Int(digits) => digits.len().cmp(&0),
        VersionItem::Qualifier(rank) => rank.cmp(&QualifierRank::Release),
        VersionItem::List(children) => compare_item_lists(children, &[]),
    }
}

fn compare_version_items(left: &VersionItem, right: &VersionItem) -> Ordering {
    match (left, right) {
        (VersionItem::Int(lhs), VersionItem::Int(rhs)) => lhs
            .len()
            .cmp(&rhs.len())
            .then_with(|| lhs.cmp(rhs)),
        (VersionItem::Int(_), _) => Ordering::Greater,
        (_, VersionItem::Int(_)) => Ordering::Less,
        (VersionItem::Qualifier(lhs), VersionItem::Qualifier(rhs)) => lhs.cmp(rhs),
        (VersionItem::List(lhs), VersionItem::List(rhs)) => compare_item_lists(lhs, rhs),
        (VersionItem::List(lhs), VersionItem::Qualifier(rhs)) => {
            compare_item_lists(lhs, std::slice::from_ref(&VersionItem::Qualifier(rhs.clone())))
        }
        (VersionItem::Qualifier(lhs), VersionItem::List(rhs)) => {
            compare_item_lists(std::slice::from_ref(&VersionItem::Qualifier(lhs.clone())), rhs)
        }
    }
}
