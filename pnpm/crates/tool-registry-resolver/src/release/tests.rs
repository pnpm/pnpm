use miette::Diagnostic;
use pnpm_github_releases::GithubApiError;

use super::ReleaseError;

fn help(from_mirror: bool) -> String {
    let error = ReleaseError::from(GithubApiError::StatusNotOk {
        url: "https://pnpr.example.com/files/~releases/-/api/repos/acme/kit/releases".to_string(),
        status: 401,
        authenticated: false,
        rate_limit_reset: None,
        from_mirror,
    });
    error
        .help()
        .expect("a refused request has help")
        .to_string()
}

#[test]
fn a_refusal_names_the_credential_that_was_sent() {
    assert!(help(true).contains("tools.github.mirror"), "{}", help(true));
    assert!(help(false).contains("GH_TOKEN"), "{}", help(false));
}
