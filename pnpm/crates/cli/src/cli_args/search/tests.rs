use super::{
    SearchArgs,
    author_name,
};
use serde_json::json;

#[test]
fn search_uses_the_publisher_when_the_author_has_no_name() {
    for (author, publisher, expected) in [
        (json!({}), "alice", Some("alice")),
        (json!({ "name": " " }), "alice", Some("alice")),
        (json!(""), "alice", Some("alice")),
        (json!(null), "alice", Some("alice")),
        (json!("bob"), "alice", Some("bob")),
        (json!({ "name": "carol" }), "alice", Some("carol")),
        (json!("\u{200B}"), "alice", Some("alice")),
        (json!({}), " ", None),
        (json!({}), "\u{200B}", None),
    ] {
        let package = serde_json::from_value(json!({
            "name": "example",
            "version": "1.0.0",
            "author": author,
            "publisher": { "username": publisher },
        }))
        .expect("parse search result");
        assert_eq!(
            author_name(&package).as_deref(),
            expected,
            "author: {author}, publisher: {publisher}",
        );
    }
}

#[test]
fn search_url_preserves_path_prefix() {
    let args = SearchArgs {
        json: false,
        search_limit: Some(10),
        registry: None,
        query: vec!["express".to_string()],
    };
    let url = args.search_url("https://registry.example/npm/", "express").unwrap();
    assert_eq!(url.as_str(), "https://registry.example/npm/-/v1/search?text=express&size=10");
    let root_url = args.search_url("https://registry.example/", "express").unwrap();
    assert_eq!(root_url.as_str(), "https://registry.example/-/v1/search?text=express&size=10");
}
