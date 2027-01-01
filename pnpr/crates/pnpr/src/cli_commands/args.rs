use clap::{
    Args,
    builder::BoolishValueParser,
    parser::ValueSource,
};
use std::{
    net::SocketAddr,
    path::PathBuf,
    time::Duration,
};

pub fn parse_cli_interval(raw: &str) -> std::result::Result<Duration, String> {
    pnpr_config::parse_interval(raw)
        .ok_or_else(|| format!("invalid interval {raw:?}; expected e.g. 30s, 5m, 1h, 1d"))
}

#[derive(Debug, Default, Clone, Args)]
pub struct ServerArgs {
    /// Address to bind to. Overrides the config's `listen`, which
    /// defaults to 127.0.0.1:7677.
    #[arg(long, env = "PNPR_LISTEN")]
    pub listen: Option<SocketAddr>,

    /// URL clients should use to reach this server. Used when
    /// rewriting `dist.tarball` URLs in served packuments. Overrides the
    /// config's `publicUrl`, which defaults to `http://<listen>`.
    #[arg(long, env = "PNPR_PUBLIC_URL")]
    pub public_url: Option<String>,

    /// Duration before a cached packument is considered stale and
    /// refetched (e.g. "5m", "300s"). A registry's `packumentTtl` overrides it.
    #[arg(long, env = "PNPR_PACKUMENT_TTL", value_parser = parse_cli_interval)]
    pub packument_ttl: Option<Duration>,

    #[command(flatten)]
    pub osv_options: OsvArgs,

    /// Directory of a built web UI to serve. Overrides the config's
    /// `ui.dir`.
    #[arg(long, env = "PNPR_UI_DIR")]
    pub ui_dir: Option<PathBuf>,

    #[command(flatten)]
    pub features: FeatureArgs,
}

impl ServerArgs {
    #[must_use]
    pub fn merge(mut self, other: Self, matches: &clap::ArgMatches) -> Self {
        if other.listen.is_some() {
            self.listen = other.listen;
        }
        if other.public_url.is_some() {
            self.public_url = other.public_url;
        }
        if other.packument_ttl.is_some() {
            self.packument_ttl = other.packument_ttl;
        }
        if other.osv_options.osv.is_some() {
            self.osv_options.osv = other.osv_options.osv;
        }
        if other.osv_options.osv_db.is_some() {
            self.osv_options.osv_db = other.osv_options.osv_db;
        }
        if other.ui_dir.is_some() {
            self.ui_dir = other.ui_dir;
        }
        if matches.value_source("disable_registry") == Some(ValueSource::CommandLine) {
            self.features.disable_registry = other.features.disable_registry;
        }
        if matches.value_source("disable_resolver") == Some(ValueSource::CommandLine) {
            self.features.disable_resolver = other.features.disable_resolver;
        }
        if matches.value_source("disable_artifacts") == Some(ValueSource::CommandLine) {
            self.features.disable_artifacts = other.features.disable_artifacts;
        }
        if matches.value_source("disable_pipeline") == Some(ValueSource::CommandLine) {
            self.features.disable_pipeline = other.features.disable_pipeline;
        }
        self
    }
}

#[derive(Debug, Default, Clone, Args)]
pub struct OsvArgs {
    /// Enable local OSV npm vulnerability checks. Requires a local OSV
    /// npm database zip at `--osv-db` or `<storage>/.osv/npm/all.zip`.
    #[arg(long, env = "PNPR_OSV", num_args = 0..=1, default_missing_value = "true", value_parser = BoolishValueParser::new())]
    pub osv: Option<bool>,

    /// Path to the local OSV npm database zip or extracted JSON directory.
    #[arg(long, env = "PNPR_OSV_DB")]
    pub osv_db: Option<PathBuf>,
}

#[derive(Debug, Default, Clone, Args)]
#[expect(clippy::struct_excessive_bools, reason = "flags mirror pnpr's `--disable-*` CLI options")]
pub struct FeatureArgs {
    /// Disable the npm-registry surface (packument/tarball reads, publish,
    /// unpublish, dist-tag, search) on this tier. The surface is enabled by default.
    #[arg(long, env = "PNPR_DISABLE_REGISTRY", num_args = 0..=1, default_missing_value = "true", value_parser = BoolishValueParser::new())]
    pub disable_registry: bool,

    /// Disable the install-accelerator surface (`/-/pnpr`, `/-/pnpr/v0/resolve`,
    /// `/-/pnpr/v0/verify-lockfile`). Overrides `resolver.enabled` from the
    /// loaded config.
    #[arg(long, env = "PNPR_DISABLE_RESOLVER", num_args = 0..=1, default_missing_value = "true", value_parser = BoolishValueParser::new())]
    pub disable_resolver: bool,

    /// Disable the signed shared-artifact surface. Overrides
    /// `artifacts.enabled` from the loaded config.
    #[arg(long, env = "PNPR_DISABLE_ARTIFACTS", num_args = 0..=1, default_missing_value = "true", value_parser = BoolishValueParser::new())]
    pub disable_artifacts: bool,

    /// Disable the pipeline run-record surface (`/-/pnpr/v0/pipeline`). Overrides
    /// `pipeline.enabled` from the loaded config.
    #[arg(long, env = "PNPR_DISABLE_PIPELINE", num_args = 0..=1, default_missing_value = "true", value_parser = BoolishValueParser::new())]
    pub disable_pipeline: bool,
}

impl FeatureArgs {
    #[must_use]
    pub fn feature_overrides(&self) -> pnpr_config::FeatureOverrides {
        pnpr_config::FeatureOverrides {
            disable_registry: self.disable_registry,
            disable_resolver: self.disable_resolver,
            disable_artifacts: self.disable_artifacts,
            disable_pipeline: self.disable_pipeline,
        }
    }
}
