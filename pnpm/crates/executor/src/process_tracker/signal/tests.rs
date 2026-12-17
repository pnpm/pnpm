use super::{
    ProcessListing,
    names_pnpm,
};

/// Linux lists a command by its file name and macOS by its path, which may
/// hold spaces.
#[test]
fn a_listing_names_each_pnpm_whatever_form_its_command_takes() {
    let listing = ProcessListing::parse(concat!(
        "    1     0 systemd\n",
        "  100     1 sh\n",
        "  101   100 pnpm\n",
        "  102   101 /Users/a user/Library/pnpm/pnpm\n",
        "  103   102 node\n",
        "  104   103 /opt/pnpm-tools/bin/node\n",
        "garbage\n",
    ));

    assert_eq!(listing.pnpm, [101, 102]);
    assert_eq!(listing.children.get(&100), Some(&vec![101]));
    assert_eq!(listing.parents.get(&104), Some(&103));
}

#[test]
fn pnpm_is_recognized_under_each_name_it_is_installed_as() {
    for command in ["pnpm", "pnpm-native", "pn", "pnpx", "pnx", "/usr/local/bin/pnpm"] {
        assert!(names_pnpm(command), "{command}");
    }
    for command in ["node", "pnpm-dev-server", "/home/pnpm/bin/node", "npm", ""] {
        assert!(!names_pnpm(command), "{command}");
    }
}

/// A pnpm relays what it receives to what it started, so only a process
/// with a pnpm between it and the root is left to that pnpm. The root is
/// the child the listing was walked from, and is never counted.
#[test]
fn only_what_a_nested_pnpm_started_is_below_it() {
    let listing = ProcessListing::parse(concat!(
        "  100     1 pnpm\n",
        "  101   100 sh\n",
        "  102   101 pnpm\n",
        "  103   102 sh\n",
        "  104   103 node\n",
        "  105   101 node\n",
    ));

    assert!(!listing.is_below_pnpm(102, 101), "the nested pnpm itself is signalled");
    assert!(listing.is_below_pnpm(103, 101));
    assert!(listing.is_below_pnpm(104, 101));
    assert!(!listing.is_below_pnpm(105, 101));
    assert!(!listing.is_below_pnpm(101, 100), "the root's own command does not count");
}
