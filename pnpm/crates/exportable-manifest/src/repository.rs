use pnpm_hosted_git::HostedGit;
use serde_json::{
    Map,
    Value,
    json,
};

/// Rewrite `repository` the way the `fixRepositoryField` step of
/// `npm pkg fix` and `npm publish` does: a non-empty string becomes a
/// `{ "type": "git", "url" }` object, and a `url` on a recognised git host
/// becomes [`HostedGit::normalized_repository_url`].
///
/// Some registries reject a bare-string `repository`. See
/// [pnpm/pnpm#12099](https://github.com/pnpm/pnpm/issues/12099).
pub fn normalize_repository(manifest: &mut Map<String, Value>) {
    let Some(repository) = manifest.get_mut("repository") else { return };
    if let Value::String(url) = repository
        && !url.is_empty()
    {
        *repository = json!({ "type": "git", "url": std::mem::take(url) });
    }
    let Some(Value::String(url)) = repository.get_mut("url") else { return };
    if let Some(normalized) =
        HostedGit::from_url(url).and_then(|hosted| hosted.normalized_repository_url())
    {
        *url = normalized;
    }
}

#[cfg(test)]
mod tests;
