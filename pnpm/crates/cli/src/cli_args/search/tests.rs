use super::{
    SearchArgs,
    author_name,
};
use serde_json::json;

#[test]
fn search_uses_the_publisher_when_the_author_has_no_name() {
    for (author, publisher, expected) in [
        (json!({}), "alice", "alice"),
        (json!({ "name": " " }), "alice", "alice"),
        (json!(""), "alice", "alice"),
        (json!(null), "alice", "alice"),
        (json!("bob"), "alice", "bob"),
        (json!({ "name": "carol" }), "alice", "carol"),
        (json!({}), " ", ""),
    ] {
        let package = serde_json::from_value(json!({
            "name": "example",
            "version": "1.0.0",
            "author": author,
            "publisher": { "username": publisher },
        }))
        .expect("parse search result");
        assert_eq!(author_name(&package), expected, "author: {author}, publisher: {publisher}");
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
