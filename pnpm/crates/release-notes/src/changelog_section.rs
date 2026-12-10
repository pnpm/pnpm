/// The section of `changelog` under the heading whose text is `version`, as
/// changesets (`## 1.4.0`) and Keep a Changelog (`## [1.4.0] - 2026-10-28`)
/// write it, up to the next heading of the same or a higher level. The
/// heading itself and the blank lines around the body are left out, and
/// headings inside fenced code blocks are not headings. `None` when no
/// heading names the version or its section is empty.
#[must_use]
pub fn find_changelog_section(changelog: &str, version: &str) -> Option<String> {
    let lines: Vec<&str> = changelog.lines().collect();
    let headings = markdown_headings(&lines);
    let (position, (start, level)) = headings
        .iter()
        .enumerate()
        .find(|(_, (line, _))| heading_names_version(lines[*line], version))?;
    let end = headings[position + 1..]
        .iter()
        .find(|(_, next_level)| next_level <= level)
        .map(|(line, _)| *line)
        .unwrap_or(lines.len());
    let body = lines[start + 1..end].join("\n");
    let body = body.trim_matches('\n').trim_end();
    (!body.trim().is_empty()).then(|| format!("{body}\n"))
}

/// `(line index, level)` of every ATX heading outside fenced code blocks
/// and list items.
fn markdown_headings(lines: &[&str]) -> Vec<(usize, usize)> {
    let mut scanner = BlockScanner::default();
    lines
        .iter()
        .enumerate()
        .filter_map(|(index, line)| Some((index, scanner.heading_of(line)?)))
        .collect()
}

/// The fenced code block and the list item the scanned line is in.
#[derive(Default)]
struct BlockScanner<'line> {
    fence: Option<&'line str>,
    /// The indentation of the open list item's content. A line indented at
    /// least this far belongs to the item.
    item_indent: Option<usize>,
}

impl<'line> BlockScanner<'line> {
    /// The level of `line`, the next line, when it is a heading outside a
    /// fenced code block and a list item.
    fn heading_of(&mut self, line: &'line str) -> Option<usize> {
        let trimmed = line.trim_start();
        let indent = line.len() - trimmed.len();
        let in_item = self.item_indent.is_some_and(|item_indent| indent >= item_indent);
        if self.fence.is_none() && !trimmed.is_empty() && !in_item {
            self.item_indent = list_item_content_indent(trimmed).map(|content| indent + content);
        }
        if let Some(marker) = fence_marker(trimmed) {
            self.toggle_fence(marker, trimmed);
            return None;
        }
        if self.fence.is_some() || in_item { None } else { heading_level(trimmed) }
    }

    fn toggle_fence(&mut self, marker: &'line str, line: &str) {
        self.fence = match self.fence {
            Some(open) if closes_fence(open, marker, line) => None,
            Some(open) => Some(open),
            None => Some(marker),
        };
    }
}

/// The indentation of the content of the list item `line` opens, relative
/// to its marker: the marker and the spaces after it. `None` when `line`
/// opens no list item.
fn list_item_content_indent(line: &str) -> Option<usize> {
    let digits =
        line.len() - line.trim_start_matches(|character: char| character.is_ascii_digit()).len();
    let after_marker = if digits > 0 {
        line[digits..].strip_prefix(['.', ')'])?
    } else {
        line.strip_prefix(['-', '*', '+'])?
    };
    let marker = line.len() - after_marker.len();
    if after_marker.is_empty() {
        return Some(marker + 1);
    }
    let spaces = after_marker.len() - after_marker.trim_start_matches(' ').len();
    (spaces > 0).then_some(marker + spaces)
}

/// The run of backticks or tildes a fence line starts with: three or more.
fn fence_marker(line: &str) -> Option<&str> {
    let character = line
        .chars()
        .next()
        .filter(|character| matches!(character, '`' | '~'))?;
    let length = line
        .chars()
        .take_while(|&next| next == character)
        .count();
    (length >= 3).then(|| &line[..length])
}

/// Whether `line`, starting with fence `marker`, closes the fence `open`
/// opened: the same character, at least as many of it, and nothing after
/// but whitespace.
fn closes_fence(open: &str, marker: &str, line: &str) -> bool {
    marker.starts_with(open) && line[marker.len()..].trim().is_empty()
}

fn heading_level(line: &str) -> Option<usize> {
    let level = line
        .chars()
        .take_while(|&character| character == '#')
        .count();
    let after = &line[level..];
    let is_heading =
        (1..=6).contains(&level) && (after.is_empty() || after.starts_with([' ', '\t']));
    is_heading.then_some(level)
}

/// Whether a heading's text, after its `#` marks, is `version`, optionally
/// in brackets, prefixed with `v`, or followed by a date.
fn heading_names_version(line: &str, version: &str) -> bool {
    let text = line
        .trim_start()
        .trim_start_matches('#')
        .trim();
    let token = match text.strip_prefix('[') {
        Some(bracketed) => bracketed
            .split(']')
            .next()
            .unwrap_or_default(),
        None => text
            .split_whitespace()
            .next()
            .unwrap_or_default(),
    };
    token.strip_prefix('v').unwrap_or(token) == version
}

#[cfg(test)]
mod tests;
