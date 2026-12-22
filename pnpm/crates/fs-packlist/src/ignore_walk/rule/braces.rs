use super::sequence::Sequence;
use std::iter;

/// Brace expansion stops after this many alternatives, or once it has
/// produced this many bytes, so a short rule of repeated `{a,b}` groups
/// cannot exhaust memory. Alternatives past either limit are dropped.
const MAX_BRACE_ALTERNATIVES: usize = 1024;
const MAX_BRACE_EXPANSION_BYTES: usize = 1 << 20;

/// Expands brace alternatives and sequences up to
/// [`MAX_BRACE_ALTERNATIVES`] and [`MAX_BRACE_EXPANSION_BYTES`].
pub(super) fn expand_braces(pattern: String) -> Vec<String> {
    let mut pending = vec![pattern];
    let mut expanded = Vec::new();
    let mut produced_bytes = 0;
    while let Some(current) = pending.pop() {
        let Some(expansion) = find_expansion(&current) else {
            expanded.push(current);
            if expanded.len() >= MAX_BRACE_ALTERNATIVES {
                break;
            }
            continue;
        };
        let Some((patterns, bytes)) = expansion.expand(
            &current,
            MAX_BRACE_ALTERNATIVES - expanded.len(),
            MAX_BRACE_EXPANSION_BYTES - produced_bytes,
        ) else {
            break;
        };
        produced_bytes += bytes;
        pending.extend(patterns.into_iter().rev());
    }
    expanded
}

enum Expansion {
    Alternation(Alternation),
    Range { open: usize, close: usize, range: Sequence },
}

impl Expansion {
    fn expand(
        &self,
        pattern: &str,
        max_arms: usize,
        byte_limit: usize,
    ) -> Option<(Vec<String>, usize)> {
        match self {
            Self::Alternation(alternation) => {
                let arms = alternation.arms(max_arms);
                let bytes = alternation.expanded_bytes(pattern, &arms);
                if bytes > byte_limit {
                    return None;
                }
                Some((alternation.expand(pattern, &arms), bytes))
            }
            Self::Range { open, close, range } => {
                range.expand(&pattern[..*open], &pattern[close + 1..], max_arms, byte_limit)
            }
        }
    }
}

/// Byte offsets of a `{`, its `}`, and the top-level commas between them.
/// At most [`MAX_BRACE_ALTERNATIVES`] commas are recorded.
struct Alternation {
    open: usize,
    close: usize,
    commas: Vec<usize>,
}

impl Alternation {
    /// The byte ranges of the first `max_arms` arms.
    fn arms(&self, max_arms: usize) -> Vec<(usize, usize)> {
        let bounds: Vec<usize> = iter::once(self.open)
            .chain(self.commas.iter().copied())
            .chain(iter::once(self.close))
            .collect();
        bounds
            .windows(2)
            .take(max_arms)
            .map(|window| (window[0] + 1, window[1]))
            .collect()
    }

    /// The bytes [`Alternation::expand`] would produce, counting each arm as
    /// at least one byte so that empty arms count too.
    fn expanded_bytes(&self, pattern: &str, arms: &[(usize, usize)]) -> usize {
        let affixes = self.open + (pattern.len() - self.close - 1) + 1;
        arms.iter()
            .map(|(start, end)| affixes + (end - start))
            .sum()
    }

    fn expand(&self, pattern: &str, arms: &[(usize, usize)]) -> Vec<String> {
        let prefix = &pattern[..self.open];
        let suffix = &pattern[self.close + 1..];
        arms.iter()
            .map(|&(start, end)| format!("{prefix}{}{suffix}", &pattern[start..end]))
            .collect()
    }
}

/// The first completed brace group with alternatives or a sequence.
fn find_expansion(pattern: &str) -> Option<Expansion> {
    let bytes = pattern.as_bytes();
    let mut open_stack: Vec<(usize, Vec<usize>)> = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'\\' => index += 1,
            b'{' => open_stack.push((index, Vec::new())),
            b',' => record_comma(&mut open_stack, index),
            b'}' => {
                if let Some((open, commas)) = open_stack.pop()
                    && let Some(expansion) = completed_expansion(pattern, open, index, commas)
                {
                    return Some(expansion);
                }
            }
            _ => {}
        }
        index += 1;
    }
    None
}

fn completed_expansion(
    pattern: &str,
    open: usize,
    close: usize,
    commas: Vec<usize>,
) -> Option<Expansion> {
    if !commas.is_empty() {
        return Some(Expansion::Alternation(Alternation { open, close, commas }));
    }
    Sequence::parse(&pattern[open + 1..close]).map(|range| Expansion::Range { open, close, range })
}

/// Records a comma for the innermost open brace, up to
/// [`MAX_BRACE_ALTERNATIVES`] commas per brace.
fn record_comma(open_stack: &mut [(usize, Vec<usize>)], index: usize) {
    if let Some((_, commas)) = open_stack.last_mut()
        && commas.len() < MAX_BRACE_ALTERNATIVES
    {
        commas.push(index);
    }
}
