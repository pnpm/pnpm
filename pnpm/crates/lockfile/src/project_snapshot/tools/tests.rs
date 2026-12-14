use crate::ProjectSnapshot;
use pretty_assertions::assert_eq;
use text_block_macros::text_block;

const YAML: &str = text_block! {
    "dependencies:"
    "  marked-in-prod:"
    "    specifier: ^1.0.0"
    "    version: 1.0.0"
    "devDependencies:"
    "  cargo-nextest:"
    "    specifier: crate:cargo-nextest@0.9.100"
    "    version: crate:0.9.100"
    "  jq:"
    "    specifier: aqua:jqlang/jq@1.8.2"
    "    version: aqua:jqlang/jq@1.8.2"
    "  marked:"
    "    specifier: ^2.0.0"
    "    version: 2.0.0"
    "  node:"
    "    specifier: runtime:24.0.0"
    "    version: runtime:24.0.0"
    "  plain:"
    "    specifier: ^3.0.0"
    "    version: 3.0.0"
    "  sibling:"
    "    specifier: link:../sibling"
    "    version: link:../sibling"
    "dependenciesMeta:"
    "  marked:"
    "    tool: true"
    "  marked-in-prod:"
    "    tool: true"
    "  plain:"
    "    optional: true"
    "  sibling:"
    "    tool: true"
};

#[test]
fn tools_are_dev_dependencies_marked_or_named_by_protocol() {
    let importer: ProjectSnapshot = serde_saphyr::from_str(YAML).unwrap();

    let mut tools: Vec<String> = importer
        .tools()
        .map(|(alias, _)| alias.to_string())
        .collect();
    tools.sort();

    assert_eq!(tools, ["cargo-nextest", "jq", "marked", "node"]);
}
