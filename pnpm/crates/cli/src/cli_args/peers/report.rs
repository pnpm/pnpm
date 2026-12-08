use super::PeersOutcome;
use miette::{
    Context,
    IntoDiagnostic,
};
use pnpm_deps_inspection_peers::{
    IssuesByProjects,
    render_peer_issues,
};

pub(super) fn report_issues(issues: &IssuesByProjects, json: bool) -> miette::Result<PeersOutcome> {
    let no_issues = issues
        .values()
        .all(|peer_issues| peer_issues.bad.is_empty() && peer_issues.missing.is_empty());

    if json {
        print_json_issues(issues)?;
    } else {
        print_text_issues(issues, no_issues);
    }

    Ok(if no_issues { PeersOutcome::NoIssues } else { PeersOutcome::IssuesFound })
}

fn print_json_issues(issues: &IssuesByProjects) -> miette::Result<()> {
    let output = serde_json::to_string_pretty(issues)
        .into_diagnostic()
        .wrap_err("serialize issues to JSON")?;
    pnpm_diagnostics::println!("{output}");
    Ok(())
}

fn print_text_issues(issues: &IssuesByProjects, no_issues: bool) {
    if no_issues {
        pnpm_diagnostics::println!("No peer dependency issues found");
    } else {
        pnpm_diagnostics::println!("Issues with peer dependencies found\n");
        pnpm_diagnostics::println!("{}", render_peer_issues(issues));
    }
}
