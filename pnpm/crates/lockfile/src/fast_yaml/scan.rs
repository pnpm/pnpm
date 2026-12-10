//! The line-oriented scanner that builds the borrowed [`Node`] tree.

use super::{
    block_scalar::parse_block_scalar,
    scalars::{
        parse_flow_value,
        resolve_plain,
        strip_comment,
    },
};
use std::borrow::Cow;

/// A parsed node of the supported subset. Scalars borrow from the input
/// unless a quoted scalar needs unescaping.
#[derive(Debug, PartialEq)]
pub(crate) enum Node<'a> {
    Null,
    Bool(bool),
    Int(i64),
    UInt(u64),
    Float(f64),
    Str(Cow<'a, str>),
    Map(Vec<(Cow<'a, str>, Node<'a>)>),
    Seq(Vec<Node<'a>>),
}

/// The parse bailed: the input is outside the supported subset or malformed.
pub(crate) struct Bail;

pub(crate) type PResult<'a, Output> = Result<Output, Bail>;

pub(crate) struct Parser<'a> {
    text: &'a str,
    pos: usize,
    depth: usize,
}

#[derive(Clone, Copy)]
enum NestingKind {
    MappingValue,
    SequenceItem,
}

pub(super) fn key_hash(key: &str) -> u64 {
    use std::hash::{
        Hash,
        Hasher,
    };
    let mut hasher = rustc_hash::FxHasher::default();
    key.hash(&mut hasher);
    hasher.finish()
}

/// A plain block key must be non-empty, contain no comment, not start with
/// `-`, and fit the simple-key cap `serde_saphyr` enforces; anything else
/// bails to it so its error is reported.
fn plain_block_key_valid(key: &str) -> bool {
    !key.is_empty()
        && !key.contains(" #")
        && !key.starts_with('-')
        && key.len() <= crate::yaml_limits::YAML_SIMPLE_KEY_MAX_LOOKAHEAD
}

impl<'a> Parser<'a> {
    pub(crate) fn new(text: &'a str) -> Self {
        Parser { text, pos: 0, depth: 0 }
    }

    pub(crate) fn parse_root(mut self) -> PResult<'a, Node<'a>> {
        self.skip_blank_and_comments()?;
        if self.at_end() {
            return Ok(Node::Null);
        }
        let indent = self.current_indent()?;
        let node = self.parse_block(indent)?;
        self.skip_blank_and_comments()?;
        if !self.at_end() {
            return Err(Bail);
        }
        Ok(node)
    }

    fn at_end(&self) -> bool {
        self.pos >= self.text.len()
    }

    pub(crate) fn at_end_pub(&self) -> bool {
        self.at_end()
    }

    pub(crate) fn advance_line_pub(&mut self) {
        self.advance_line();
    }

    pub(crate) fn line_terminated_pub(&self) -> bool {
        self.text[self.pos..].contains('\n')
    }

    /// The current line without its newline, and its indent.
    pub(crate) fn line_and_indent(&self) -> (&'a str, usize) {
        let line = self.line();
        let indent = line.len() - line.trim_start_matches(' ').len();
        (line, indent)
    }

    /// The current line without its newline.
    fn line(&self) -> &'a str {
        let end = match self.text[self.pos..].find('\n') {
            Some(offset) => self.pos + offset,
            None => self.text.len(),
        };
        let line = &self.text[self.pos..end];
        line.strip_suffix('\r').unwrap_or(line)
    }

    fn advance_line(&mut self) {
        self.pos = match self.text[self.pos..].find('\n') {
            Some(offset) => self.pos + offset + 1,
            None => self.text.len(),
        };
    }

    /// Blank lines and whole-line comments never carry a node. A line
    /// indented with a tab is malformed, not a comment.
    fn skip_blank_and_comments(&mut self) -> PResult<'a, ()> {
        while !self.at_end() {
            let line = self.line();
            if line.starts_with('\t') {
                return Err(Bail);
            }
            let trimmed = line.trim_start_matches(' ');
            if trimmed.is_empty() || trimmed.starts_with('#') {
                self.advance_line();
            } else {
                return Ok(());
            }
        }
        Ok(())
    }

    /// The indent of the current line, `Err` when it is indented with a tab.
    fn current_indent(&self) -> PResult<'a, usize> {
        let line = self.line();
        let indent = line.len() - line.trim_start_matches(' ').len();
        if line[indent..].starts_with('\t') {
            return Err(Bail);
        }
        Ok(indent)
    }

    /// The content of the current line past `indent`.
    fn content(&self, indent: usize) -> &'a str {
        &self.line()[indent..]
    }

    fn is_seq_line(content: &str) -> bool {
        content == "-" || content.starts_with("- ")
    }

    /// A block mapping or sequence whose entries sit at `indent`.
    fn parse_block(&mut self, indent: usize) -> PResult<'a, Node<'a>> {
        if self.depth >= super::scalars::MAX_NESTING_DEPTH {
            return Err(Bail);
        }
        self.depth += 1;
        let node = if Self::is_seq_line(self.content(indent)) {
            self.parse_seq(indent)
        } else {
            self.parse_map(indent, None)
        };
        self.depth -= 1;
        node
    }

    fn parse_map(
        &mut self,
        indent: usize,
        first: Option<(Cow<'a, str>, Node<'a>)>,
    ) -> PResult<'a, Node<'a>> {
        let mut entries = Vec::new();
        // Hash the key, not store a borrow of it: `serde_saphyr` rejects
        // duplicate keys, so bail and let it report them. FxHash's fixed
        // seed keeps the set free of the per-map `RandomState` syscall
        // that dominated parse time; a hash collision only causes a safe
        // bail.
        let mut seen = rustc_hash::FxHashSet::default();
        if let Some((key, value)) = first {
            if !seen.insert(key_hash(&key)) {
                return Err(Bail);
            }
            entries.push((key, value));
        }
        while let Some(line_indent) = self.next_content_indent(indent)? {
            let content = self.content(line_indent);
            if Self::is_seq_line(content) {
                return Err(Bail);
            }
            let (key, rest) = Self::parse_key(content)?;
            if !seen.insert(key_hash(&key)) {
                return Err(Bail);
            }
            let value = self.parse_value(rest, line_indent)?;
            entries.push((key, value));
        }
        Ok(Node::Map(entries))
    }

    fn parse_seq(&mut self, indent: usize) -> PResult<'a, Node<'a>> {
        let mut items = Vec::new();
        while let Some(line_indent) = self.next_content_indent(indent)? {
            let content = self.content(line_indent);
            if !Self::is_seq_line(content) {
                return Err(Bail);
            }
            items.push(self.parse_seq_item(&content[1..], line_indent)?);
        }
        Ok(Node::Seq(items))
    }

    /// The next content line's indent when it belongs to a block at `indent`:
    /// `Some(indent)` for an entry at exactly `indent`, `None` when the block
    /// ends, `Err` on a deeper indent, which is malformed here.
    fn next_content_indent(&mut self, indent: usize) -> PResult<'a, Option<usize>> {
        self.skip_blank_and_comments()?;
        if self.at_end() {
            return Ok(None);
        }
        let line_indent = self.current_indent()?;
        if line_indent < indent {
            return Ok(None);
        }
        if line_indent > indent {
            return Err(Bail);
        }
        Ok(Some(line_indent))
    }

    /// One `- ...` item: a nested block, an inline map entry sharing the
    /// dash line, or a scalar or flow value.
    fn parse_seq_item(&mut self, rest: &'a str, indent: usize) -> PResult<'a, Node<'a>> {
        let trimmed = rest.trim_start_matches(' ');
        if trimmed.is_empty() || trimmed.starts_with('#') {
            self.advance_line();
            // A `-` at the item's own indent is a sibling, not a child.
            return self.parse_nested(indent, NestingKind::SequenceItem);
        }
        if !rest.starts_with(' ') {
            return Err(Bail);
        }
        let separator_spaces = rest.len() - rest.trim_start_matches(' ').len();
        let inline = &rest[separator_spaces..];
        let item_indent = indent + 1 + separator_spaces;
        if let Ok((key, value_rest)) = Self::parse_key(inline) {
            let first_value = self.parse_value(value_rest, item_indent)?;
            self.parse_map(item_indent, Some((key, first_value)))
        } else {
            let item = Self::parse_inline(inline)?;
            self.advance_line();
            Ok(item)
        }
    }

    /// The value of a `key:` whose text after the colon is `rest`, the key
    /// sitting at `entry_indent`. Consumes the key's line. An empty `rest`
    /// means a nested block on the following lines, or null.
    fn parse_value(&mut self, rest: &'a str, entry_indent: usize) -> PResult<'a, Node<'a>> {
        let inline = rest.trim_start_matches(' ');
        if inline.is_empty() || inline.starts_with('#') {
            self.advance_line();
            return self.parse_nested(entry_indent, NestingKind::MappingValue);
        }
        if inline.as_bytes()[0] == b'|' {
            return parse_block_scalar(self, inline, entry_indent);
        }
        if inline.as_bytes()[0] == b'>' {
            // Folded scalars bail; the lockfile emitter never writes them.
            return Err(Bail);
        }
        let node = Self::parse_inline(inline)?;
        self.advance_line();
        Ok(node)
    }

    /// The block nested under an entry at `entry_indent`, with the cursor
    /// past the entry's own line: the next content line at a deeper indent,
    /// or, for a mapping key, a sequence at the entry's own indent. For a
    /// sequence item a `-` at the same indent is a sibling, not a child.
    fn parse_nested(
        &mut self,
        entry_indent: usize,
        nesting_kind: NestingKind,
    ) -> PResult<'a, Node<'a>> {
        let saved = self.pos;
        self.skip_blank_and_comments()?;
        if self.at_end() {
            return Ok(Node::Null);
        }
        let nested_indent = self.current_indent()?;
        if nested_indent > entry_indent {
            return self.parse_block(nested_indent);
        }
        if matches!(nesting_kind, NestingKind::MappingValue)
            && nested_indent == entry_indent
            && Self::is_seq_line(self.content(nested_indent))
        {
            return self.parse_block(nested_indent);
        }
        self.pos = saved;
        Ok(Node::Null)
    }

    /// A `key:` line's key and the text after the colon. `content` starts at
    /// the key, not at the line.
    fn parse_key(content: &'a str) -> PResult<'a, (Cow<'a, str>, &'a str)> {
        if let Some(quoted) = content.strip_prefix('\'') {
            return Self::parse_quoted_key(quoted, content);
        }
        if content.starts_with([
            '"', '?', '&', '*', '!', '%', '@', '`', '{', '[', '|', '>', ',', ']', '}',
        ]) {
            return Err(Bail);
        }
        Self::parse_plain_key(content)
    }

    fn parse_quoted_key(quoted: &'a str, content: &'a str) -> PResult<'a, (Cow<'a, str>, &'a str)> {
        let (key, consumed) = super::scalars::parse_single_quoted(quoted)?;
        let after = &content[1 + consumed..];
        // After a quoted key the `:` must be followed by a space or EOL.
        if !after.starts_with(':')
            || !(after.len() == 1 || after.as_bytes()[1] == b' ')
            || key.len() > crate::yaml_limits::YAML_SIMPLE_KEY_MAX_LOOKAHEAD
        {
            return Err(Bail);
        }
        Ok((key, &after[1..]))
    }

    fn parse_plain_key(content: &'a str) -> PResult<'a, (Cow<'a, str>, &'a str)> {
        let bytes = content.as_bytes();
        for (index, &byte) in bytes.iter().enumerate() {
            // A tab never separates a key from its value.
            if byte == b'\t' {
                return Err(Bail);
            }
            if byte == b':' && (index + 1 == bytes.len() || bytes[index + 1] == b' ') {
                let key = content[..index].trim_end_matches(' ');
                if !plain_block_key_valid(key) {
                    return Err(Bail);
                }
                return Ok((Cow::Borrowed(key), &content[index + 1..]));
            }
        }
        Err(Bail)
    }

    /// A value written on the entry's own line: a plain or quoted scalar, or
    /// a flow collection. `inline` runs to the end of the line.
    fn parse_inline(inline: &'a str) -> PResult<'a, Node<'a>> {
        let bytes = inline.as_bytes();
        match bytes[0] {
            b'{' | b'[' => Self::parse_flow(inline),
            b'\'' => Self::parse_quoted_inline(inline, super::scalars::parse_single_quoted),
            b'"' => Self::parse_quoted_inline(inline, super::scalars::parse_double_quoted),
            b'|' | b'>' | b'&' | b'*' | b'!' | b'%' | b'@' | b'`' | b',' | b':' | b']' | b'}' => {
                Err(Bail)
            }
            b'-' | b'?' if bytes.len() == 1 || bytes[1] == b' ' => Err(Bail),
            _ => {
                if inline.contains('\t') {
                    return Err(Bail);
                }
                let plain = strip_comment(inline).trim_end_matches(' ');
                // A mapping separator inside a plain value is invalid block
                // YAML; bail so `serde_saphyr` reports it.
                if plain.contains(": ") || plain.ends_with(':') {
                    return Err(Bail);
                }
                Ok(resolve_plain(plain))
            }
        }
    }

    fn parse_flow(inline: &'a str) -> PResult<'a, Node<'a>> {
        let mut cursor = 0;
        let node = parse_flow_value(inline, &mut cursor, 0)?;
        super::scalars::skip_flow_spaces(inline, &mut cursor);
        if cursor != inline.len() {
            return Err(Bail);
        }
        Ok(node)
    }

    fn parse_quoted_inline(
        inline: &'a str,
        parse_quoted: super::scalars::QuotedParser<'a>,
    ) -> PResult<'a, Node<'a>> {
        let (value, consumed) = parse_quoted(&inline[1..])?;
        if !inline[1 + consumed..].trim_start_matches(' ').is_empty() {
            return Err(Bail);
        }
        Ok(Node::Str(value))
    }
}
