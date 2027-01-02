use super::{
    TokenError,
    generate_token_ids,
    redact_token_argument,
    registry::TokenItem,
    resolve_key_to_remove,
};
use crate::cli_args::{
    CliArgs,
    cli_command::CliCommand,
};
use clap::Parser;

#[test]
fn generates_unique_shortest_ids() {
    let mut tokens = vec![
        TokenItem {
            key: "abcdef111111".to_string(),
            token: "abcdef".to_string(),
            id: None,
            name: None,
            created: None,
            readonly: false,
            cidr_whitelist: None,
        },
        TokenItem {
            key: "abcdef222222".to_string(),
            token: "abcdef".to_string(),
            id: None,
            name: None,
            created: None,
            readonly: false,
            cidr_whitelist: None,
        },
        TokenItem {
            key: "123456789012".to_string(),
            token: "123456".to_string(),
            id: None,
            name: None,
            created: None,
            readonly: false,
            cidr_whitelist: None,
        },
    ];

    generate_token_ids(&mut tokens);

    assert_eq!(tokens[0].id.as_deref(), Some("abcdef1"));
    assert_eq!(tokens[1].id.as_deref(), Some("abcdef2"));
    assert_eq!(tokens[2].id.as_deref(), Some("123456"));
}

#[test]
fn parses_token_cli_args() {
    let args = CliArgs::try_parse_from(["pacquet", "token", "list", "--json"]).unwrap();
    let CliCommand::Token(token_args) = args.command else {
        panic!("expected Token command");
    };
    assert!(token_args.json);
    assert_eq!(token_args.params, ["list"]);

    let args = CliArgs::try_parse_from([
        "pacquet",
        "token",
        "create",
        "--read-only",
        "--cidr",
        "10.0.0.0/8,192.168.0.0/16",
    ])
    .unwrap();
    let CliCommand::Token(token_args) = args.command else {
        panic!("expected Token command");
    };
    assert!(token_args.read_only);
    assert_eq!(token_args.cidr, ["10.0.0.0/8", "192.168.0.0/16"]);
    assert_eq!(token_args.params, ["create"]);
}

#[test]
fn skips_prefix_lengths_inside_a_multibyte_character() {
    let mut tokens = vec![TokenItem {
        key: "abcdeéf".to_string(),
        token: "abcde".to_string(),
        id: None,
        name: None,
        created: None,
        readonly: false,
        cidr_whitelist: None,
    }];

    generate_token_ids(&mut tokens);

    assert_eq!(tokens[0].id.as_deref(), Some("abcdeé"));
}

#[test]
fn redacts_long_token_arguments() {
    assert_eq!(redact_token_argument("abcdef"), "abcdef");
    assert_eq!(redact_token_argument("npm_secretvalue"), "npm_secr…");
}

#[test]
fn redaction_strips_control_characters() {
    assert_eq!(redact_token_argument("ab\u{1b}[2Jcd"), "ab[2Jcd");
}

#[test]
fn resolve_key_to_remove_rejects_empty_and_blank_identifiers() {
    let first = TokenItem {
        key: "abcdef111111".to_string(),
        token: "abcdef".to_string(),
        id: None,
        name: None,
        created: None,
        readonly: false,
        cidr_whitelist: None,
    };
    let second = TokenItem {
        key: "123456789012".to_string(),
        token: "123456".to_string(),
        id: None,
        name: None,
        created: None,
        readonly: false,
        cidr_whitelist: None,
    };
    let single = [first.clone()];
    let multiple = [first, second];

    for input in ["", "   "] {
        let single_err = resolve_key_to_remove(input, &single).unwrap_err();
        assert!(
            matches!(single_err.downcast_ref::<TokenError>(), Some(TokenError::KeyRequired)),
            "expected KeyRequired for {input:?} on single token, got {single_err:?}",
        );
        let multiple_err = resolve_key_to_remove(input, &multiple).unwrap_err();
        assert!(
            matches!(multiple_err.downcast_ref::<TokenError>(), Some(TokenError::KeyRequired)),
            "expected KeyRequired for {input:?} on multiple tokens, got {multiple_err:?}",
        );
    }

    assert_eq!(resolve_key_to_remove("abcdef", &single).unwrap(), "abcdef111111");
}
