use super::{
    apply,
    drop_context_no_newline_markers,
    strip_cr_from_extended_headers,
};
use diffy::Patch;
use pretty_assertions::assert_eq;
use text_block_macros::text_block_fnl;

fn applied(original: &str, patch: &str) -> String {
    let patch = Patch::from_str(patch).expect("parse patch");
    apply(original, &patch).expect("apply patch")
}

/// A patch whose final hunk line is context and whose file has no final
/// newline. `git diff` marks the context line rather than an
/// insertion/deletion, which a byte-exact matcher reads as a missing
/// newline and rejects.
#[test]
fn applies_when_the_last_hunk_line_is_context_without_a_final_newline() {
    let original = "one\ntwo\nthree\nfour";
    let patch = "\
--- a/file.txt
+++ b/file.txt
@@ -1,4 +1,4 @@
 one
-two
+TWO
 three
 four
\\ No newline at end of file
";
    assert_eq!(applied(original, patch), "one\nTWO\nthree\nfour");
}

/// The same shape with a final newline still round-trips.
#[test]
fn keeps_a_final_newline_when_the_file_has_one() {
    let original = "one\ntwo\nthree\nfour\n";
    let patch = "\
--- a/file.txt
+++ b/file.txt
@@ -1,4 +1,4 @@
 one
-two
+TWO
 three
 four
";
    assert_eq!(applied(original, patch), "one\nTWO\nthree\nfour\n");
}

/// An LF patch against a CRLF file. The replaced line takes the patch's
/// LF ending; every untouched line keeps its `\r`.
#[test]
fn applies_an_lf_patch_to_a_crlf_file() {
    let original = "one\r\ntwo\r\nthree\r\n";
    let patch = "\
--- a/file.txt
+++ b/file.txt
@@ -1,3 +1,3 @@
 one
-two
+TWO
 three
";
    assert_eq!(applied(original, patch), "one\r\nTWO\nthree\r\n");
}

/// A hunk whose recorded line numbers drifted still applies, up to
/// twenty lines either side.
#[test]
fn finds_a_hunk_that_moved_within_the_fuzzing_window() {
    let original = "pad\npad\npad\none\ntwo\nthree\n";
    let patch = "\
--- a/file.txt
+++ b/file.txt
@@ -1,3 +1,3 @@
 one
-two
+TWO
 three
";
    assert_eq!(applied(original, patch), "pad\npad\npad\none\nTWO\nthree\n");
}

/// Dropping the final newline is expressed as a replacement pair whose
/// insertion carries the annotation.
#[test]
fn removes_a_final_newline_when_the_insertion_is_annotated() {
    let original = "one\ntwo\n";
    let patch = "\
--- a/file.txt
+++ b/file.txt
@@ -1,2 +1,2 @@
 one
-two
+TWO
\\ No newline at end of file
";
    assert_eq!(applied(original, patch), "one\nTWO");
}

/// Adding a final newline: only the deletion carries the annotation.
#[test]
fn adds_a_final_newline_when_only_the_deletion_is_annotated() {
    let original = "one\ntwo";
    let patch = "\
--- a/file.txt
+++ b/file.txt
@@ -1,2 +1,2 @@
 one
-two
\\ No newline at end of file
+TWO
";
    assert_eq!(applied(original, patch), "one\nTWO\n");
}

/// `git diff --ignore-cr-at-eol` writes lines appended to a file without a
/// final newline as context followed by the insertion.
#[test]
fn appends_after_an_unterminated_last_line_matched_as_context() {
    let original = "function f() {\n  return 1;\n}\nmodule.exports = f;";
    let patch = "\
--- a/index.js
+++ b/index.js
@@ -2,3 +2,6 @@ function f() {
   return 1;
 }
 module.exports = f;
+function g() {
+  return 2;
+}
\\ No newline at end of file
";
    assert_eq!(
        applied(original, patch),
        "function f() {\n  return 1;\n}\nmodule.exports = f;\nfunction g() {\n  return 2;\n}",
    );
}

/// `pnpm patch-commit` strips the patch's final `\ No newline at end of
/// file` marker, so an append that keeps the file without a final newline
/// reaches the applier unmarked.
#[test]
fn keeps_an_unterminated_file_unterminated_after_an_unmarked_append() {
    let original = "one\ntwo";
    let patch = "\
--- a/file.txt
+++ b/file.txt
@@ -1,2 +1,3 @@
 one
 two
+three
";
    assert_eq!(applied(original, patch), "one\ntwo\nthree");
}

/// Context that matches nothing is still a failure, the tolerances
/// widen what counts as a match, they don't make the applier accept a
/// patch written against different content.
#[test]
fn rejects_a_hunk_whose_context_does_not_match() {
    let patch = Patch::from_str(
        "\
--- a/file.txt
+++ b/file.txt
@@ -1,2 +1,2 @@
 nowhere
-two
+TWO
",
    )
    .expect("parse patch");
    let error = apply("one\ntwo\n", &patch).expect_err("must not apply");
    assert_eq!(error, "error applying hunk #1");
}

/// A hunk start past `isize::MAX` is untrusted input, it fails the hunk
/// rather than overflowing when the fuzz offsets are added.
#[test]
fn rejects_a_hunk_whose_start_line_overflows() {
    let patch = Patch::from_str(
        "\
--- a/file.txt
+++ b/file.txt
@@ -18446744073709551615,0 +1 @@
+x
",
    )
    .expect("parse patch");
    let error = apply("x\n", &patch).expect_err("must not apply");
    assert_eq!(error, "error applying hunk #1");
}

/// Several hunks are located against the unpatched file, so an earlier
/// hunk's edits don't shift a later one out from under its own match.
#[test]
fn applies_several_hunks_against_the_same_baseline() {
    let original = "a\nb\nc\nd\ne\nf\ng\nh\ni\nj\nk\nl\n";
    let patch = "\
--- a/file.txt
+++ b/file.txt
@@ -1,3 +1,4 @@
 a
+A
 b
 c
@@ -10,3 +11,3 @@
 j
-k
+K
 l
";
    assert_eq!(applied(original, patch), "a\nA\nb\nc\nd\ne\nf\ng\nh\ni\nj\nK\nl\n");
}

#[test]
fn applies_several_zero_context_insertions_against_the_same_baseline() {
    let original = text_block_fnl! {
        "a"
        "b"
        "c"
        "d"
        "e"
        "f"
        "g"
        "h"
        "i"
        "j"
        "k"
        "l"
    };
    let patch = text_block_fnl! {
        "--- a/file.txt"
        "+++ b/file.txt"
        "@@ -0,0 +1 @@"
        "+START"
        "@@ -1,0 +3 @@"
        "+A"
        "@@ -6,0 +9 @@"
        "+F"
        "@@ -12,0 +16 @@"
        "+END"
    };
    let expected = text_block_fnl! {
        "START"
        "a"
        "A"
        "b"
        "c"
        "d"
        "e"
        "f"
        "F"
        "g"
        "h"
        "i"
        "j"
        "k"
        "l"
        "END"
    };
    let after = applied(original, patch);
    eprintln!("{after}");
    assert_eq!(after, expected);
}

#[test]
fn applies_zero_context_insertions_after_deletion_and_replacement_shifts() {
    let original = text_block_fnl! {
        "a"
        "b"
        "c"
        "d"
        "e"
        "f"
        "g"
        "h"
        "i"
        "j"
        "k"
        "l"
    };
    let patch = text_block_fnl! {
        "--- a/file.txt"
        "+++ b/file.txt"
        "@@ -1,2 +0,0 @@"
        "-a"
        "-b"
        "@@ -3,0 +2 @@"
        "+C"
        "@@ -5 +4,2 @@"
        "-e"
        "+E1"
        "+E2"
        "@@ -7,0 +8,2 @@"
        "+G1"
        "+G2"
        "@@ -10 +12 @@"
        "-j"
        "+J"
        "@@ -12,0 +15 @@"
        "+END"
    };
    let expected = text_block_fnl! {
        "c"
        "C"
        "d"
        "E1"
        "E2"
        "f"
        "g"
        "G1"
        "G2"
        "h"
        "i"
        "J"
        "k"
        "l"
        "END"
    };
    let after = applied(original, patch);
    eprintln!("{after}");
    assert_eq!(after, expected);
}

/// The markers on a deleted and an inserted line carry the final newline
/// change. Lines that only look like the marker, such as those of a `.patch`
/// file shipped inside a package, are file content.
#[test]
fn drops_only_the_no_newline_markers_that_follow_context() {
    let patch = text_block_fnl! {
        "@@ -1,3 +1 @@"
        " one"
        r"\ No newline at end of file"
        "-two"
        "-"
        "@@ -5,3 +3,2 @@"
        " five"
        ""
        r"\ No newline at end of file"
        "-"
        "@@ -9,2 +8,2 @@"
        " nine"
        "-ten"
        r"\ No newline at end of file"
        "+TEN"
        r"\ No newline at end of file"
        "@@ -12,2 +12,3 @@"
        r" \ No newline at end of file"
        r"+\ No newline at end of file"
        r" \ No newline at end of file"
        r"\ No newline at end of file"
    };
    let expected = text_block_fnl! {
        "@@ -1,3 +1 @@"
        " one"
        "-two"
        "-"
        "@@ -5,3 +3,2 @@"
        " five"
        ""
        "-"
        "@@ -9,2 +8,2 @@"
        " nine"
        "-ten"
        r"\ No newline at end of file"
        "+TEN"
        r"\ No newline at end of file"
        "@@ -12,2 +12,3 @@"
        r" \ No newline at end of file"
        r"+\ No newline at end of file"
        r" \ No newline at end of file"
    };
    assert_eq!(drop_context_no_newline_markers(patch.to_string()), expected);
    assert_eq!(
        drop_context_no_newline_markers(patch.to_string().replace('\n', "\r\n")),
        expected.to_string().replace('\n', "\r\n"),
    );
}

/// Only the extended headers whose value `diffy` matches exactly lose
/// their `\r`: the `index`/`similarity index` line diffy ignores, the
/// `---`/`+++` paths, and hunk content all keep it.
#[test]
fn strips_the_carriage_return_from_value_headers_only() {
    let patch = text_block_fnl! {
        "diff --git a/file.txt b/file.txt"
        "old mode 100644"
        "new mode 100755"
        "rename from old.txt"
        "copy to new.txt"
        "similarity index 100%"
        "index 1111111..2222222 100644"
        "--- a/file.txt"
        "@@ -1 +1 @@"
        "-one"
        "+two"
    };
    let normalized = strip_cr_from_extended_headers(patch.to_string().replace('\n', "\r\n"));

    assert_eq!(
        normalized.split('\n').collect::<Vec<_>>(),
        [
            "diff --git a/file.txt b/file.txt",
            "old mode 100644",
            "new mode 100755",
            "rename from old.txt",
            "copy to new.txt",
            "similarity index 100%\r",
            "index 1111111..2222222 100644\r",
            "--- a/file.txt\r",
            "@@ -1 +1 @@\r",
            "-one\r",
            "+two\r",
            "",
        ],
    );
}

/// A CRLF patch saved without a final newline ends its last header in a
/// bare `\r`.
#[test]
fn strips_the_carriage_return_from_an_unterminated_final_header() {
    let normalized = strip_cr_from_extended_headers(
        "diff --git a/run.sh b/run.sh\r\nnew mode 100755\r".to_string(),
    );

    assert_eq!(normalized, "diff --git a/run.sh b/run.sh\nnew mode 100755");
}
