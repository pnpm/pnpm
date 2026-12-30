use super::scalar_aliases::byte_range;
use serde_saphyr::granit_parser::{
    Scanner,
    StrInput,
    TokenType,
};
use std::collections::HashMap;

/// Tag positions, keyed by where the tagged node's content starts. YAML path
/// queries report spans that leave a node's tag out.
#[derive(Default)]
pub struct NodeTags {
    tag_starts: HashMap<usize, usize>,
}

impl NodeTags {
    #[must_use]
    pub fn new(source: &str) -> Self {
        let mut tags = Self::default();
        if !source.contains('!') {
            return tags;
        }
        // The tag's start, and where the properties and comments after it end.
        let mut pending: Option<(usize, usize)> = None;
        for token in Scanner::new(StrInput::new(source)).map_while(Result::ok) {
            let (span, token) = token.into_parts();
            let range = byte_range(span);
            match (token, &mut pending) {
                (TokenType::Tag(..), _) => pending = Some((range.start, range.end)),
                (TokenType::Anchor(_), Some((_, end))) => *end = range.end,
                (TokenType::Comment(_), Some((_, end))) => {
                    // A comment on a block scalar's header comes after the content starts.
                    if source[*end..range.start].trim_ascii().is_empty() {
                        *end = range.end;
                    }
                }
                (_, Some((tag_start, end))) => {
                    let content_start = source.len() - source[*end..].trim_ascii_start().len();
                    tags.tag_starts.insert(content_start, *tag_start);
                    pending = None;
                }
                (_, None) => {}
            }
        }
        tags
    }

    /// Where the node starts, counting its tag, given where its content starts.
    #[must_use]
    pub fn node_start(&self, content_start: usize) -> usize {
        self.tag_starts
            .get(&content_start)
            .copied()
            .unwrap_or(content_start)
    }
}
