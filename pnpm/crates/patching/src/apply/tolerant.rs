//! Hunk application with pnpm's tolerances.
//!
//! pnpm 11's applier (`@pnpm/patching.apply-patch`, derived from
//! patch-package) has a matcher that is deliberately loose in two ways
//! [`diffy::apply`] is not, and real patch files in the wild depend on
//! both:
//!
//! 1. Lines are compared with trailing whitespace stripped, so an LF
//!    patch applies to a CRLF file (and a hunk whose last line is
//!    context applies to a file with no final newline).
//! 2. A hunk that doesn't match at its recorded position is retried up
//!    to twenty lines either side of it.
//!
//! Some tolerances apply before the patch is parsed; see
//! [`strip_cr_from_extended_headers`] and
//! [`drop_context_no_newline_markers`].
//!
//! The file is modeled as `split('\n')` throughout (the same
//! representation pnpm 11's applier uses) so a line's own ending is
//! whatever the surrounding text carried: untouched CRLF lines keep
//! their `\r`, replacement lines take the patch's LF, and a file
//! without a final newline keeps that shape through the round trip.

use diffy::{
    Line,
    Patch,
};

/// How far either side of its recorded position a hunk is retried
/// before the patch is rejected.
const MAX_FUZZING_OFFSET: isize = 20;

const NO_NEWLINE_MARKER: &str = r"\ No newline at end of file";

/// Remove each `\ No newline at end of file` marker that follows a context
/// line, leaving every other line untouched.
//
// `pnpm patch-commit` diffs with `--ignore-cr-at-eol`, which counts a line
// that only lost its final newline as unchanged, so git prints it as context
// carrying the marker, followed by the deletions after it. `diffy` rejects
// anything but the end of the hunk after a marked context line. Both
// pnpm 11's applier and `apply` ignore that marker, so dropping it loses
// nothing.
pub(super) fn drop_context_no_newline_markers(text: String) -> String {
    if !text.contains(NO_NEWLINE_MARKER) {
        return text;
    }
    let mut kept = String::with_capacity(text.len());
    let mut follows_context = false;
    for line in text.split_inclusive('\n') {
        if follows_context && line.starts_with(NO_NEWLINE_MARKER) {
            follows_context = false;
            continue;
        }
        // `diffy` reads an empty line inside a hunk as context too.
        follows_context = line.starts_with([' ', '\n']) || line.starts_with("\r\n");
        kept.push_str(line);
    }
    kept
}

/// Give a space prefix to each hunk line that is only a CRLF line break.
///
/// Editors strip the space from a blank context line. [`diffy`] reads the
/// resulting `\n` line as context, but rejects the `\r\n` one a CRLF patch
/// file has. pnpm 11's parser reads both as context.
pub(super) fn mark_blank_crlf_context_lines(text: String) -> String {
    if !text.contains("\n\r\n") {
        return text;
    }
    let mut kept = String::with_capacity(text.len());
    let mut in_hunk = false;
    for line in text.split_inclusive('\n') {
        if line.starts_with("@@") {
            in_hunk = true;
        } else if line.starts_with("diff --git ") {
            in_hunk = false;
        } else if in_hunk && line == "\r\n" {
            kept.push(' ');
        }
        kept.push_str(line);
    }
    kept
}

/// Split a unified diff without `diff --git` lines into its file records,
/// each starting at a `---` line that a `+++` line follows outside a hunk.
/// The first record keeps any preamble.
///
/// [`diffy`] parses such records one after another, but rejects a `---`
/// header that follows a deletion marked `\ No newline at end of file`,
/// taking it for one more deleted line. pnpm 11's parser starts a new record
/// at each `--- a/` line.
pub(super) fn unidiff_records(text: &str) -> Vec<&str> {
    let mut header_starts = Vec::new();
    let mut pending_header: Option<usize> = None;
    let mut hunk = HunkLinesLeft::default();
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        let line_start = offset;
        offset += line.len();
        let header = pending_header.take();
        if hunk.consume(line) {
            continue;
        }
        match header {
            Some(start) if line.starts_with("+++ ") => header_starts.push(start),
            _ => pending_header = line.starts_with("--- ").then_some(line_start),
        }
        if line.starts_with("@@ ") {
            hunk = HunkLinesLeft::of_header(line);
        }
    }
    split_before(
        text,
        header_starts
            .get(1..)
            .unwrap_or_default(),
    )
}

fn split_before<'a>(text: &'a str, starts: &[usize]) -> Vec<&'a str> {
    let mut records = Vec::with_capacity(starts.len() + 1);
    let mut from = 0;
    for &start in starts {
        records.push(&text[from..start]);
        from = start;
    }
    records.push(&text[from..]);
    records
}

/// The pre-image and post-image lines a hunk header announces that its body
/// has not yet supplied.
#[derive(Default)]
struct HunkLinesLeft {
    old: usize,
    new: usize,
}

/// The length of a `start,len` range, which is one when it is left out.
fn range_len(range: &str) -> &str {
    range.split_once(',').map_or("1", |(_, len)| len)
}

impl HunkLinesLeft {
    /// Read the counts of an `@@ -l,s +l,s @@` header. A count left out is
    /// one; a header that does not parse announces no lines.
    fn of_header(line: &str) -> Self {
        let mut ranges = line.split_whitespace().skip(1);
        let mut count = |sign: char| {
            ranges
                .next()
                .and_then(|range| range.strip_prefix(sign))
                .map(range_len)
                .map(str::parse)
                .and_then(Result::ok)
                .unwrap_or(0)
        };
        let old = count('-');
        let new = count('+');
        HunkLinesLeft { old, new }
    }

    /// Count `line` against the hunk, returning whether it belongs to it.
    fn consume(&mut self, line: &str) -> bool {
        if self.old == 0 && self.new == 0 {
            return false;
        }
        match line.as_bytes().first() {
            Some(b'-') => self.old = self.old.saturating_sub(1),
            Some(b'+') => self.new = self.new.saturating_sub(1),
            Some(b'\\') => {}
            _ => {
                self.old = self.old.saturating_sub(1);
                self.new = self.new.saturating_sub(1);
            }
        }
        true
    }
}

/// The git extended headers whose value [`diffy`] matches exactly: the
/// file modes, the rename and copy paths, and the `diff --git` line the
/// path fallback reads. No hunk line can begin with one of these, so a
/// line that matches is a header and not content.
const VALUE_EXTENDED_HEADERS: [&str; 9] = [
    "diff --git ",
    "old mode ",
    "new mode ",
    "new file mode ",
    "deleted file mode ",
    "rename from ",
    "rename to ",
    "copy from ",
    "copy to ",
];

/// Drop the carriage return a CRLF patch file leaves on its git extended
/// header lines.
///
/// [`diffy`]'s git-header parser strips only the trailing `\n`, so on a
/// patch saved with CRLF line endings each of those values keeps its `\r`
/// and then fails the match it feeds: `invalid file mode: 100644`, an
/// unparsable rename path, or an invalid `diff --git` fallback. Hunk
/// lines are left alone, a `\r` there is content both pnpm 11's applier and
/// [`diffy`] preserve, and an LF patch for a CRLF file relies on it.
pub(super) fn strip_cr_from_extended_headers(text: String) -> String {
    if !text.contains('\r') {
        return text;
    }
    let mut kept = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        let (content, newline) = match line.strip_suffix('\n') {
            Some(content) => (content, "\n"),
            None => (line, ""),
        };
        let header = content
            .strip_suffix('\r')
            .filter(|header| {
                VALUE_EXTENDED_HEADERS
                    .iter()
                    .any(|prefix| header.starts_with(prefix))
            });
        match header {
            Some(header) => {
                kept.push_str(header);
                kept.push_str(newline);
            }
            None => kept.push_str(line),
        }
    }
    kept
}

/// Apply every hunk of `patch` to `original`.
///
/// Hunks are located against the unpatched file and only then spliced
/// in, so one hunk's edits can't shift another out from under its own
/// match, the recorded line numbers all address the same baseline.
///
/// The error carries `diffy`'s wording so the diagnostic a failed patch
/// produces stays the same whichever matcher rejected it.
pub(super) fn apply(original: &str, patch: &Patch<'_, str>) -> Result<String, String> {
    let mut lines: Vec<&str> = original.split('\n').collect();

    let modifications = plan_modifications(patch, &lines)?;

    let mut offset = 0_isize;
    for modification in modifications {
        match modification {
            Modification::Splice { index, delete, insert } => {
                // Clamped rather than trusted: the positions were found
                // against the unpatched file, so a patch whose hunks
                // overlap can shift one past the end. JavaScript's
                // `splice` clamps too, and a patch file is untrusted
                // input, an out-of-range index must not panic.
                let at = to_usize(to_isize(index) + offset).min(lines.len());
                offset += to_isize(insert.len()) - to_isize(delete);
                lines.splice(at..(at + delete).min(lines.len()), insert);
            }
            Modification::Pop => {
                lines.pop();
            }
            Modification::Push => lines.push(""),
        }
    }

    Ok(lines.join("\n"))
}

/// Where each hunk lands in `lines`, allowing the fuzz offsets.
fn plan_modifications<'a>(
    patch: &'a Patch<'_, str>,
    lines: &[&str],
) -> Result<Vec<Modification<'a>>, String> {
    let mut modifications = Vec::new();
    for (index, hunk) in patch.hunks().iter().enumerate() {
        let parts = split_into_parts(hunk.lines());
        let old_range = hunk.old_range();
        // Empty ranges name the gap after the line; nonempty ranges are one-based.
        let start = to_isize(old_range.start()) - isize::from(!old_range.is_empty());
        let matched = fuzzing_offsets()
            .find_map(|offset| {
                let start = start.checked_add(offset)?;
                evaluate_hunk(&parts, lines, start, old_range.len())
            })
            .ok_or_else(|| format!("error applying hunk #{}", index + 1))?;
        modifications.extend(matched);
    }
    Ok(modifications)
}

/// The positions a hunk is tried at, relative to its recorded one:
/// `0, -1, 1, -2, 2, …` out to [`MAX_FUZZING_OFFSET`].
fn fuzzing_offsets() -> impl Iterator<Item = isize> {
    std::iter::once(0).chain((1..=MAX_FUZZING_OFFSET).flat_map(|offset| [-offset, offset]))
}

/// A run of consecutive same-kind lines within a hunk, holding each
/// line without its ending. `ends_file` marks the run whose last line
/// carried the `\ No newline at end of file` annotation, the pre-image
/// (for a deletion) or post-image (for an insertion) ends there without
/// a final newline.
struct Part<'a> {
    kind: Kind,
    lines: Vec<&'a str>,
    ends_file: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Context,
    Delete,
    Insert,
}

/// An edit to the `split('\n')` line list, recorded while matching and
/// replayed afterwards. `Push` / `Pop` add and remove the trailing
/// empty element that stands for the file's final newline.
enum Modification<'a> {
    Splice { index: usize, delete: usize, insert: Vec<&'a str> },
    Pop,
    Push,
}

fn split_into_parts<'a>(lines: &[Line<'a, str>]) -> Vec<Part<'a>> {
    let mut parts: Vec<Part<'a>> = Vec::new();
    for line in lines {
        let (kind, text) = match *line {
            Line::Context(text) => (Kind::Context, text),
            Line::Delete(text) => (Kind::Delete, text),
            Line::Insert(text) => (Kind::Insert, text),
        };
        let ends_file = !text.ends_with('\n');
        let text = text.strip_suffix('\n').unwrap_or(text);
        match parts.last_mut() {
            Some(part) if part.kind == kind => {
                part.lines.push(text);
                part.ends_file = ends_file;
            }
            _ => parts.push(Part { kind, lines: vec![text], ends_file }),
        }
    }
    parts
}

/// Match `parts` against `lines` starting at `start`, returning the
/// edits that applying the hunk there implies, or `None` when the
/// context doesn't line up.
fn evaluate_hunk<'a>(
    parts: &[Part<'a>],
    lines: &[&str],
    start: isize,
    pre_image_len: usize,
) -> Option<Vec<Modification<'a>>> {
    if start < 0 {
        return None;
    }
    let mut index = to_usize(start);
    if lines.len().checked_sub(index)? < pre_image_len {
        return None;
    }

    let mut modifications = Vec::new();
    let mut pre_image_end = PreImageEnd::Elsewhere;
    for part in parts {
        match part.kind {
            Kind::Context | Kind::Delete => {
                index = match_pre_image(part, lines, index)?;
                pre_image_end = PreImageEnd::of(part, lines, index);
                if part.kind == Kind::Delete {
                    push_deletion(&mut modifications, part, index);
                }
            }
            Kind::Insert => push_insertion(&mut modifications, part, index, pre_image_end),
        }
    }
    Some(modifications)
}

/// Where the pre-image lines walked so far stop in the file.
#[derive(Clone, Copy, PartialEq, Eq)]
enum PreImageEnd {
    /// On the file's last line, which has no final newline, although the
    /// hunk carries no `\ No newline at end of file` marker for it.
    UnterminatedLastLine,
    Elsewhere,
}

impl PreImageEnd {
    fn of(part: &Part<'_>, lines: &[&str], index: usize) -> Self {
        let unterminated = !part.ends_file
            && index == lines.len()
            && lines
                .last()
                .is_some_and(|line| !line.is_empty());
        if unterminated { PreImageEnd::UnterminatedLastLine } else { PreImageEnd::Elsewhere }
    }
}

/// Walk the pre-image lines of one part past `index`, returning where it
/// ends, or `None` when the file does not carry them there.
fn match_pre_image(part: &Part<'_>, lines: &[&str], mut index: usize) -> Option<usize> {
    for line in &part.lines {
        if !lines_are_equal(lines.get(index)?, line) {
            return None;
        }
        index += 1;
    }
    Some(index)
}

/// `end` is where the deleted run ends, so the splice starts that many
/// lines back.
fn push_deletion<'a>(modifications: &mut Vec<Modification<'a>>, part: &Part<'a>, end: usize) {
    modifications.push(Modification::Splice {
        index: end - part.lines.len(),
        delete: part.lines.len(),
        insert: Vec::new(),
    });
    // The deleted run ended the pre-image without a newline; unless an
    // insertion says otherwise, the post-image gets one.
    if part.ends_file {
        modifications.push(Modification::Push);
    }
}

fn push_insertion<'a>(
    modifications: &mut Vec<Modification<'a>>,
    part: &Part<'a>,
    index: usize,
    pre_image_end: PreImageEnd,
) {
    // `git diff --ignore-cr-at-eol`, which `pnpm patch-commit` runs, writes
    // lines appended to a file without a final newline as context followed
    // by the insertion. The newline is restored so that the insertion's
    // `Pop` removes it rather than the last inserted line.
    if part.ends_file && pre_image_end == PreImageEnd::UnterminatedLastLine {
        modifications.push(Modification::Push);
    }
    modifications.push(Modification::Splice { index, delete: 0, insert: part.lines.clone() });
    if part.ends_file {
        modifications.push(Modification::Pop);
    }
}

/// Trailing whitespace is ignored, which is what lets an LF patch match
/// a CRLF file: the `\r` the file carries is whitespace the patch's
/// context lines don't have.
fn lines_are_equal(file_line: &str, patch_line: &str) -> bool {
    file_line.trim_end() == patch_line.trim_end()
}

fn to_isize(value: usize) -> isize {
    isize::try_from(value).unwrap_or(isize::MAX)
}

fn to_usize(value: isize) -> usize {
    usize::try_from(value).unwrap_or(0)
}

#[cfg(test)]
mod tests;
