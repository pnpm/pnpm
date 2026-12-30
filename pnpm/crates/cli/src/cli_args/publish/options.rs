use pnpm_config::Config;
use pnpm_publish::{
    OidcHttpOptions,
    PublishPackedPkgOptions,
};

use super::{
    PublishArgs,
    PublishTarget,
};
use crate::cli_args::release_notes::notes_registries;

impl PublishArgs {
    /// Runs before git checks, packing, and any upload, so a rejected flag
    /// combination changes nothing.
    pub(super) fn validate_publish_flags(
        &self,
        config: &Config,
        recursive: bool,
        target: PublishTarget,
    ) -> miette::Result<()> {
        match target {
            PublishTarget::Registry => {}
            PublishTarget::Staging => self.publish_options(config, None, target).validate()?,
        }
        if self.flags.batch && !recursive {
            return Err(miette::miette!(
                code = "ERR_PNPM_BATCH_PUBLISH_REQUIRES_RECURSIVE",
                help = r#"Run "pnpm publish -r --batch" to publish all workspace packages in a single request."#,
                "--batch can only be used together with --recursive",
            ));
        }
        self.validate_new_version()?;
        Ok(())
    }

    /// Staging ignores a configured `publishWaitTimeout`; only an explicit
    /// flag reaches [`PublishPackedPkgOptions::validate`] there.
    pub(super) fn publish_options(
        &self,
        config: &Config,
        otp: Option<String>,
        target: PublishTarget,
    ) -> PublishPackedPkgOptions {
        let (stage, default_wait_timeout) = match target {
            PublishTarget::Registry => (false, config.publish_wait_timeout),
            PublishTarget::Staging => (true, 0),
        };
        PublishPackedPkgOptions {
            dry_run: self.flags.dry_run,
            stage,
            wait_timeout: std::time::Duration::from_millis(
                self.flags.registry.publish_wait_timeout.unwrap_or(default_wait_timeout),
            ),
            registry: pnpm_publish::PublishRegistryOptions {
                default: config.registry.clone(),
                scoped: config.registries_by_scope.clone(),
                access: self.access(config),
                tag: self.tag(config),
                otp,
                provenance: self.provenance(config),
                http: OidcHttpOptions {
                    fetch_retries: Some(config.fetch_retries),
                    fetch_retry_factor: Some(f64::from(config.fetch_retry_factor)),
                    fetch_retry_maxtimeout: Some(config.fetch_retry_maxtimeout),
                    fetch_retry_mintimeout: Some(config.fetch_retry_mintimeout),
                    fetch_timeout: Some(config.fetch_timeout),
                },
            },
            release_notes: self.release_notes_target(config),
            pnpr_registries: notes_registries(config),
        }
    }

    /// `--access`, else the `access` setting. See [`pnpm_publish::resolve_access`]
    /// for why the value is not validated here.
    fn access(&self, config: &Config) -> Option<String> {
        self.flags.registry.access.clone().or_else(|| config.access.clone())
    }

    /// `--tag`, else the `tag` setting, else `latest`.
    fn tag(&self, config: &Config) -> String {
        self.flags.registry.tag
            .clone()
            .or_else(|| config.tag.clone())
            .unwrap_or_else(|| "latest".to_owned())
    }

    /// `None` leaves the decision to the OIDC flow.
    fn provenance(&self, config: &Config) -> Option<bool> {
        let flags = &self.flags.registry;
        if flags.provenance {
            Some(true)
        } else if flags.no_provenance {
            Some(false)
        } else {
            config.provenance
        }
    }
}
