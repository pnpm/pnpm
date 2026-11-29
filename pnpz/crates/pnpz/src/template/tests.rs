use super::{
    Segment,
    UnterminatedPlaceholderError,
    segments,
};
use pretty_assertions::assert_eq;

#[test]
fn splits_text_from_placeholders() {
    assert_eq!(
        segments("${cacert}/etc/ssl/${other}").unwrap(),
        [
            Segment::Text(""),
            Segment::Package("cacert"),
            Segment::Text("/etc/ssl/"),
            Segment::Package("other"),
            Segment::Text(""),
        ],
    );
    assert_eq!(segments("plain $HOME }").unwrap(), [Segment::Text("plain $HOME }")]);
}

#[test]
fn rejects_a_placeholder_that_never_closes() {
    assert_eq!(segments("${cacert/etc"), Err(UnterminatedPlaceholderError));
}
