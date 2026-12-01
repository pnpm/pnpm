//! Unified diff output that the patch applier parses back line for line.
//!
//! Lines end only at LF, as the applier reads them. `similar` also ends a
//! line at a bare CR, so its line tokenizer and hunk formatter are not used.

use std::{
    fmt,
    time::Instant,
};

const CONTEXT_LINES: usize = 3;

/// Writes the `---`, `+++` and hunk lines of one file's text change.
///
/// Past `deadline`, the hunks are coarser but still apply.
pub(super) fn write_text_patch(
    output: &mut impl fmt::Write,
    [old_name, new_name]: [&str; 2],
    [old_text, new_text]: [&str; 2],
    deadline: Instant,
) -> fmt::Result {
    let old_lines: Vec<_> = old_text.split_inclusive('\n').collect();
    let new_lines: Vec<_> = new_text.split_inclusive('\n').collect();
    let diff = similar::TextDiff::configure()
        .algorithm(similar::Algorithm::Myers)
        .deadline(deadline)
        .diff_slices(&old_lines, &new_lines);
    writeln!(output, "--- {old_name}\n+++ {new_name}")?;
    for hunk in diff.grouped_ops(CONTEXT_LINES) {
        let (Some(first), Some(last)) = (hunk.first(), hunk.last()) else {
            continue;
        };
        writeln!(
            output,
            "@@ -{} +{} @@",
            HunkRange(first.old_range().start, last.old_range().end),
            HunkRange(first.new_range().start, last.new_range().end),
        )?;
        for change in hunk
            .iter()
            .flat_map(|op| diff.iter_changes(op))
        {
            write_hunk_line(output, change.tag(), change.value())?;
        }
    }
    Ok(())
}

fn write_hunk_line(
    output: &mut impl fmt::Write,
    tag: similar::ChangeTag,
    line: &str,
) -> fmt::Result {
    let marker = match tag {
        similar::ChangeTag::Equal => ' ',
        similar::ChangeTag::Delete => '-',
        similar::ChangeTag::Insert => '+',
    };
    output.write_char(marker)?;
    output.write_str(line)?;
    if !line.ends_with('\n') {
        output.write_str("\n\\ No newline at end of file\n")?;
    }
    Ok(())
}

/// A `start,length` hunk range over zero-based, half-open line indexes.
struct HunkRange(usize, usize);

impl fmt::Display for HunkRange {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self(start, end) = *self;
        match end - start {
            0 => write!(formatter, "{start},0"),
            1 => write!(formatter, "{}", start + 1),
            length => write!(formatter, "{},{length}", start + 1),
        }
    }
}

/// `prefix/path`, quoted the way git quotes a path that holds a `"`.
///
/// The caller rejects control characters and backslashes in `path`, so a
/// double quote is the only byte left that needs an escape.
pub(super) fn patch_path(prefix: &str, path: &str) -> String {
    if path.contains('"') {
        format!(r#""{prefix}/{}""#, path.replace('"', r#"\""#))
    } else {
        format!("{prefix}/{path}")
    }
}
