//! Literal (`|`) block scalars. Folded (`>`) scalars bail to
//! `serde_saphyr`: the lockfile emitter never writes them, and folding rules
//! around more-indented lines are subtle enough that the general parser
//! should own them.

use super::scan::{
    Bail,
    Node,
    PResult,
    Parser,
};
use std::borrow::Cow;

/// A block scalar's header: `|` plus optional chomping (`+`/`-`) and an
/// optional indentation indicator, then a comment at most. The content is
/// the following lines indented deeper than the entry.
pub(crate) fn parse_block_scalar<'a>(
    parser: &mut Parser<'a>,
    header: &'a str,
    entry_indent: usize,
) -> PResult<'a, Node<'a>> {
    let (chomping, indent_indicator) = parse_header(header)?;
    parser.advance_line_pub();
    let (lines, trailing_blanks) = collect_content(parser, entry_indent, indent_indicator)?;
    Ok(Node::Str(Cow::Owned(render_literal(&lines, chomping, trailing_blanks))))
}

/// The chomping mode of a block scalar header.
#[derive(Clone, Copy, PartialEq)]
enum Chomping {
    Clip,
    Strip,
    Keep,
}

/// Validate the header and return its chomping mode and indentation
/// indicator, if any. The rest of the line must be empty or a comment.
fn parse_header(header: &str) -> PResult<'static, (Chomping, Option<usize>)> {
    let bytes = header.as_bytes();
    let mut index = 1;
    let mut chomping = Chomping::Clip;
    let mut indicator = None;
    while index < bytes.len() && matches!(bytes[index], b'0'..=b'9' | b'+' | b'-') {
        // A chomping indicator may appear only once.
        if matches!(bytes[index], b'+' | b'-') && chomping != Chomping::Clip {
            return Err(Bail);
        }
        match bytes[index] {
            b'+' => chomping = Chomping::Keep,
            b'-' => chomping = Chomping::Strip,
            // The indentation indicator is a single digit 1-9.
            digit @ b'1'..=b'9' if indicator.is_none() => indicator = Some((digit - b'0') as usize),
            b'0'..=b'9' => return Err(Bail),
            _ => {}
        }
        index += 1;
    }
    // After the indicator characters only a comment may follow, and a `#`
    // starts one only after whitespace.
    let rest = &header[index..];
    if !rest.is_empty() && !is_comment(rest) {
        return Err(Bail);
    }
    Ok((chomping, indicator))
}

/// Whether the rest of a header line is a comment: `#` after whitespace.
fn is_comment(rest: &str) -> bool {
    rest.starts_with(" #") || rest.starts_with("\t#")
}

/// The block's content lines with the block indent stripped, and how many
/// trailing blank lines were dropped. An explicit indentation indicator
/// fixes the content's indent at `entry_indent + indicator`.
fn collect_content<'a>(
    parser: &mut Parser<'a>,
    entry_indent: usize,
    indent_indicator: Option<usize>,
) -> PResult<'a, (Vec<&'a str>, usize)> {
    let mut block_indent = indent_indicator.map(|indicator| entry_indent + indicator);
    let mut lines: Vec<&'a str> = Vec::new();
    while !parser.at_end_pub() {
        let Some(line) = parse_content_line(parser, entry_indent, &mut block_indent)? else {
            break;
        };
        lines.push(line);
    }
    let mut trailing_blanks = 0;
    while lines.last() == Some(&"") {
        lines.pop();
        trailing_blanks += 1;
    }
    Ok((lines, trailing_blanks))
}

fn parse_content_line<'a>(
    parser: &mut Parser<'a>,
    entry_indent: usize,
    block_indent: &mut Option<usize>,
) -> PResult<'a, Option<&'a str>> {
    let (line, indent) = parser.line_and_indent();
    // A blank line can still contain spaces that belong to an over-indented
    // literal scalar line.
    if line.bytes().all(|byte| byte == b' ') {
        if !parser.line_terminated_pub() {
            return Err(Bail);
        }
        let content = match *block_indent {
            Some(expected) if indent > expected => &line[expected..],
            _ => "",
        };
        parser.advance_line_pub();
        return Ok(Some(content));
    }
    if indent <= entry_indent {
        return Ok(None);
    }
    if !parser.line_terminated_pub() {
        return Err(Bail);
    }
    let expected = *block_indent.get_or_insert(indent);
    if indent < expected {
        return Err(Bail);
    }
    parser.advance_line_pub();
    Ok(Some(&line[expected..]))
}

fn render_literal(lines: &[&str], chomping: Chomping, trailing_blanks: usize) -> String {
    let mut text = lines.join("\n");
    match chomping {
        Chomping::Keep => {
            let trailing_breaks = trailing_blanks + usize::from(!lines.is_empty());
            for _ in 0..trailing_breaks {
                text.push('\n');
            }
        }
        Chomping::Clip if !lines.is_empty() => text.push('\n'),
        Chomping::Clip | Chomping::Strip => {}
    }
    text
}
