use super::launcher_script;

#[test]
fn launcher_quotes_the_host_node_executable_without_path_lookup() {
    let script = launcher_script(
        "/opt/Node Versions/it's/bin/node",
        "/opt/pnpm/wasm/run.mjs",
        "/opt/pnpm/wasm/pnpm.wasm",
    )
    .expect("generate launcher");

    assert!(script.starts_with(
        "#!/bin/sh\n':' //; exec '/opt/Node Versions/it'\\''s/bin/node' \"$0\" \"$@\"\n"
    ));
    assert!(!script.contains("/usr/bin/env node"));
}

#[test]
fn launcher_rejects_javascript_line_terminators_in_node_path() {
    for line_terminator in ['\n', '\r', '\u{2028}', '\u{2029}'] {
        let error = launcher_script(
            &format!("/opt/Node{line_terminator}Versions/node"),
            "/opt/pnpm/wasm/run.mjs",
            "/opt/pnpm/wasm/pnpm.wasm",
        )
        .expect_err("a line terminator cannot be represented in the launcher");

        assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
    }
}
