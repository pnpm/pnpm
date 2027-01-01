//! `pnpm search`: search for packages in the registry.

use crate::cli_args::{
    registry_client::{
        apply_auth_and_otp,
        build_registry_client,
        join_registry_url,
        resolve_registries_with_override,
    },
    sanitize::{
        DEFAULT_ERROR_BODY_LIMIT,
        read_sanitized_error_body,
        sanitize,
    },
};
use clap::Args;
use derive_more::{
    Display,
    Error,
};
use miette::{
    Diagnostic,
    IntoDiagnostic,
    WrapErr,
};
use owo_colors::{
    OwoColorize,
    Stream,
};
use pnpm_config::Config;
use pnpm_network::{
    redact_and_sanitize,
    send_with_retry,
};
use serde::{
    Deserialize,
    Serialize,
};
use std::borrow::Cow;

#[derive(Debug, Display, Error, Diagnostic)]
#[non_exhaustive]
pub enum SearchError {
    #[display("Search query is required. Usage: pnpm search <keyword>")]
    #[diagnostic(code(ERR_PNPM_MISSING_SEARCH_QUERY))]
    MissingQuery,

    #[display("Search failed with status {status}: {status_text}{detail}")]
    #[diagnostic(code(ERR_PNPM_SEARCH_FAILED))]
    SearchFailed { status: u16, status_text: String, detail: String },

    #[display("Network request failed: {message}")]
    #[diagnostic(code(ERR_PNPM_SEARCH_FAILED))]
    NetworkError { message: String },
}

#[derive(Debug, Args)]
pub struct SearchArgs {
    /// Show search results in JSON format.
    #[clap(long)]
    pub json: bool,

    /// Maximum number of results to show (default: 20).
    #[clap(long = "search-limit")]
    pub search_limit: Option<u32>,

    /// Registry URL to search in.
    #[clap(long)]
    pub registry: Option<String>,

    /// Search query terms.
    pub query: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchAuthor {
    #[serde(default)]
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum AuthorInfo {
    Object(SearchAuthor),
    String(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchPublisher {
    pub username: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchMaintainer {
    pub username: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchPackage {
    pub name: String,
    pub version: String,
    pub description: Option<String>,
    pub date: Option<String>,
    pub author: Option<AuthorInfo>,
    pub publisher: Option<SearchPublisher>,
    pub maintainers: Option<Vec<SearchMaintainer>>,
    pub keywords: Option<Vec<String>>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RawSearchResult {
    pub package: serde_json::Value,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RegistrySearchResponse {
    pub objects: Vec<RawSearchResult>,
}

impl SearchArgs {
    pub async fn run(&self, config: &Config) -> miette::Result<String> {
        let query_string = self.query.join(" ");
        if query_string.is_empty() {
            return Err(SearchError::MissingQuery.into());
        }

        let registries = resolve_registries_with_override(config, self.registry.as_deref());
        let default_registry = registries
            .get("default")
            .map(String::as_str)
            .unwrap_or(config.registry.as_str());
        let search_url = self.search_url(default_registry, &query_string)?;

        let auth_header = config.auth_headers.for_url(default_registry);
        let http_client = build_registry_client(config)?;
        let retry_opts = config.retry_opts();

        let (client, response) =
            send_with_retry(&http_client, search_url.as_str(), retry_opts, |client| {
                apply_auth_and_otp(client.get(search_url.as_str()), auth_header.as_deref(), None)
            })
            .await
            .map_err(|error| SearchError::NetworkError {
                message: redact_and_sanitize(&error.to_string()),
            })?;

        if !response.status().is_success() {
            return Err(search_request_failed(response).await.into());
        }

        let data = response
            .json::<RegistrySearchResponse>()
            .await
            .into_diagnostic()
            .wrap_err("parsing the search response")?;

        drop(client);
        self.render(data)
    }

    fn search_url(&self, registry_url: &str, query_string: &str) -> miette::Result<url::Url> {
        let mut search_url = join_registry_url(registry_url, "-/v1/search")
            .into_diagnostic()
            .wrap_err("building search endpoint URL")?;
        search_url
            .query_pairs_mut()
            .append_pair("text", query_string)
            .append_pair("size", &self.search_limit.unwrap_or(20).to_string());
        Ok(search_url)
    }

    /// The results as JSON or as one block per package.
    fn render(&self, data: RegistrySearchResponse) -> miette::Result<String> {
        if self.json {
            let packages: Vec<&serde_json::Value> = data.objects
                .iter()
                .map(|obj| &obj.package)
                .collect();
            return serde_json::to_string_pretty(&packages)
                .into_diagnostic()
                .wrap_err("formatting search results as JSON");
        }

        if data.objects.is_empty() {
            return Ok("No packages found".to_string());
        }

        let mut formatted_packages = Vec::new();
        for obj in data.objects {
            let pkg: SearchPackage = serde_json::from_value(obj.package)
                .into_diagnostic()
                .wrap_err("deserializing package search result")?;
            formatted_packages.push(format_package(&pkg));
        }

        Ok(formatted_packages.join("\n\n"))
    }
}

/// The registry's own explanation of a rejected search, when it sent one.
async fn search_request_failed(response: reqwest::Response) -> SearchError {
    let (status, status_text, body) =
        read_sanitized_error_body(response, DEFAULT_ERROR_BODY_LIMIT).await;
    let detail = if body.is_empty() { String::new() } else { format!(". {body}") };
    SearchError::SearchFailed { status: status.as_u16(), status_text, detail }
}

fn format_package(pkg: &SearchPackage) -> String {
    let date = pkg.date
        .as_deref()
        .and_then(|date_str| date_str.split('T').next())
        .unwrap_or_default()
        .to_owned();

    let mut lines = Vec::new();
    lines.push(bold(&pkg.name));

    if let Some(ref desc) = pkg.description {
        lines.push(sanitize(desc).into_owned());
    }

    let mut version_line = vec![format!("Version {}", sanitize(&pkg.version))];
    if !date.is_empty() {
        version_line.push(format!("published {date}"));
    }
    if let Some(author) = author_name(pkg) {
        version_line.push(format!("by {author}"));
    }
    lines.push(version_line.join(" "));

    if let Some(ref maintainers) = pkg.maintainers
        && !maintainers.is_empty()
    {
        let usernames: Vec<String> = maintainers
            .iter()
            .map(|maintainer| sanitize(&maintainer.username).into_owned())
            .collect();
        lines.push(format!("Maintainers: {}", usernames.join(", ")));
    }

    if let Some(ref keywords) = pkg.keywords
        && !keywords.is_empty()
    {
        let sanitized_keywords: Vec<String> = keywords
            .iter()
            .map(|keyword| sanitize(keyword))
            .map(Cow::into_owned)
            .collect();
        lines.push(format!("Keywords: {}", sanitized_keywords.join(", ")));
    }

    lines.push(bright_blue(&format!("https://npmx.dev/package/{}", pkg.name)));

    lines.join("\n")
}

/// The sanitized name to credit. The publisher stands in for a package whose
/// author has no visible name.
fn author_name(pkg: &SearchPackage) -> Option<Cow<'_, str>> {
    let author = pkg.author
        .as_ref()
        .map(|author| match author {
            AuthorInfo::Object(author) => author.name.as_str(),
            AuthorInfo::String(author) => author.as_str(),
        });
    let publisher = pkg.publisher.as_ref().map(|publisher| publisher.username.as_str());
    [author, publisher]
        .into_iter()
        .flatten()
        .map(sanitize)
        .find(|name| !name.trim().is_empty())
}

fn bold(text: &str) -> String {
    let cleaned = sanitize(text);
    cleaned
        .as_ref()
        .if_supports_color(Stream::Stdout, |t| t.bold())
        .to_string()
}

fn bright_blue(text: &str) -> String {
    let cleaned = sanitize(text);
    cleaned
        .as_ref()
        .if_supports_color(Stream::Stdout, |t| t.bright_blue())
        .to_string()
}

#[cfg(test)]
mod tests;
