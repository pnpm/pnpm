pub(super) fn remove_ds_store_diff_blocks(diff: &str) -> String {
    let mut kept = String::new();
    let mut current = String::new();
    for line in diff.split_inclusive('\n') {
        if line.starts_with("diff --git ") {
            push_non_ds_store_block(&mut kept, &current);
            current.clear();
        }
        current.push_str(line);
    }
    push_non_ds_store_block(&mut kept, &current);
    kept
}

fn push_non_ds_store_block(output: &mut String, block: &str) {
    let header = block.lines().next().unwrap_or_default();
    if !block.is_empty() && !is_ds_store_diff_header(header) {
        output.push_str(block);
    }
}

fn is_ds_store_diff_header(header: &str) -> bool {
    let mut parts = header.split_whitespace();
    matches!(parts.next(), Some("diff"))
        && matches!(parts.next(), Some("--git"))
        && parts
            .take(2)
            .all(|path| path.rsplit('/').next() == Some(".DS_Store"))
}
