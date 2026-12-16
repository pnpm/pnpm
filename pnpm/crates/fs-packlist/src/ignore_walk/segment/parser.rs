use super::{
    CharClass,
    ClassItem,
    ExtglobKind,
    LiteralCase,
    Node,
    PosixClass,
};

/// Extglobs nested deeper than this are read literally, so a crafted rule
/// cannot exhaust the stack while it is parsed.
const MAX_EXTGLOB_NESTING: usize = 8;

/// The chars that end one alternative of an extglob.
const EXTGLOB_DELIMITERS: [char; 2] = ['|', ')'];

pub(super) struct Parser<'a> {
    chars: &'a [char],
    pos: usize,
    /// How many extglobs enclose the current position.
    nesting: usize,
    literal_case: LiteralCase,
}

impl<'a> Parser<'a> {
    pub(super) fn new(chars: &'a [char], literal_case: LiteralCase) -> Self {
        Self { chars, pos: 0, nesting: 0, literal_case }
    }

    /// Parses until the end or an unconsumed char of `delimiters`.
    pub(super) fn parse_sequence(&mut self, delimiters: &[char]) -> Vec<Node> {
        let mut nodes = Vec::new();
        while let Some(&current) = self.chars.get(self.pos) {
            if delimiters.contains(&current) {
                break;
            }
            let node = self.parse_node(current);
            if !(matches!(node, Node::AnyRun) && matches!(nodes.last(), Some(Node::AnyRun))) {
                nodes.push(node);
            }
        }
        nodes
    }

    fn parse_node(&mut self, current: char) -> Node {
        if let Some(kind) = extglob_kind(current)
            && self.chars.get(self.pos + 1) == Some(&'(')
            && self.nesting < MAX_EXTGLOB_NESTING
            && let Some(node) = self.try_parse_extglob(kind)
        {
            return node;
        }
        if current == '['
            && let Some(class) = self.try_parse_class()
        {
            return Node::Class(class);
        }
        self.pos += 1;
        match current {
            '*' => Node::AnyRun,
            '?' => Node::AnyChar,
            '\\' => match self.chars.get(self.pos) {
                Some(&escaped) => {
                    self.pos += 1;
                    self.literal(escaped)
                }
                None => self.literal('\\'),
            },
            literal => self.literal(literal),
        }
    }

    fn literal(&self, literal: char) -> Node {
        match self.literal_case {
            LiteralCase::Unicode => Node::Literal(literal),
            LiteralCase::Ascii | LiteralCase::Exact => Node::AsciiLiteral(literal),
        }
    }

    /// An unclosed extglob is not one: the parser rewinds and reads it literally.
    fn try_parse_extglob(&mut self, kind: ExtglobKind) -> Option<Node> {
        let start = self.pos;
        self.pos += 2;
        self.nesting += 1;
        let alternatives = self.parse_alternatives();
        self.nesting -= 1;
        if alternatives.is_none() {
            self.pos = start;
        }
        alternatives.map(|alternatives| Node::Extglob(kind, alternatives))
    }

    /// The `|`-separated alternatives up to and including the closing `)`.
    fn parse_alternatives(&mut self) -> Option<Vec<Vec<Node>>> {
        let mut alternatives = Vec::new();
        loop {
            alternatives.push(self.parse_sequence(&EXTGLOB_DELIMITERS));
            match self.chars.get(self.pos)? {
                '|' => self.pos += 1,
                ')' => {
                    self.pos += 1;
                    return Some(alternatives);
                }
                _ => unreachable!("parse_sequence stops only at `|`, `)`, or the end"),
            }
        }
    }

    /// An unclosed class is not one: the caller reads its `[` literally.
    fn try_parse_class(&mut self) -> Option<CharClass> {
        let mut pos = self.pos + 1;
        let negated = matches!(self.chars.get(pos), Some('!' | '^'));
        if negated {
            pos += 1;
        }
        let mut items = Vec::new();
        let first = pos;
        loop {
            let &current = self.chars.get(pos)?;
            if current == ']' && pos > first {
                self.pos = pos + 1;
                return Some(CharClass { negated, items });
            }
            let (item, next) = parse_class_item(self.chars, pos)?;
            items.push(item);
            pos = next;
        }
    }
}

fn parse_class_item(chars: &[char], pos: usize) -> Option<(ClassItem, usize)> {
    if chars.get(pos) == Some(&'[')
        && let Some((posix, next)) = parse_posix_class(chars, pos)
    {
        return Some((ClassItem::Posix(posix), next));
    }
    let (low, after_low) = class_char(chars, pos)?;
    let (high, next) = match (chars.get(after_low), chars.get(after_low + 1)) {
        (Some('-'), Some(&after_dash)) if after_dash != ']' => class_char(chars, after_low + 1)?,
        _ => (low, after_low),
    };
    Some((ClassItem::Range(low, high), next))
}

fn extglob_kind(current: char) -> Option<ExtglobKind> {
    match current {
        '@' => Some(ExtglobKind::One),
        '?' => Some(ExtglobKind::ZeroOrOne),
        '+' => Some(ExtglobKind::OneOrMore),
        '*' => Some(ExtglobKind::ZeroOrMore),
        '!' => Some(ExtglobKind::Not),
        _ => None,
    }
}

fn class_char(chars: &[char], pos: usize) -> Option<(char, usize)> {
    match chars.get(pos)? {
        '\\' => chars
            .get(pos + 1)
            .map(|&escaped| (escaped, pos + 2)),
        &literal => Some((literal, pos + 1)),
    }
}

fn parse_posix_class(chars: &[char], pos: usize) -> Option<(PosixClass, usize)> {
    if chars.get(pos + 1) != Some(&':') {
        return None;
    }
    let rest: String = chars[pos + 2..].iter().collect();
    let name_len = rest.find(":]")?;
    let class: PosixClass = match &rest[..name_len] {
        "alnum" => char::is_alphanumeric,
        "alpha" => char::is_alphabetic,
        "ascii" => |current| current.is_ascii(),
        "blank" => |current| current == ' ' || current == '\t',
        "cntrl" => char::is_control,
        "digit" => |current| current.is_ascii_digit(),
        "graph" => |current| !current.is_control() && !current.is_whitespace(),
        "lower" => char::is_lowercase,
        "print" => |current| !current.is_control(),
        "punct" => |current| current.is_ascii_punctuation(),
        "space" => char::is_whitespace,
        "upper" => char::is_uppercase,
        "word" => |current| current.is_alphanumeric() || current == '_',
        "xdigit" => |current| current.is_ascii_hexdigit(),
        _ => return None,
    };
    Some((class, pos + 2 + rest[..name_len].chars().count() + 2))
}
