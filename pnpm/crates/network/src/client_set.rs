//! The clients one TLS configuration is served by.

use super::{
    NetworkSettings,
    RedirectGuard,
    TlsConfig,
    TlsError,
    client_builder::{
        ClientBuildInputs,
        ClientVariant,
        build_client_with_root_fallback,
    },
    proxy::NoProxyMatcher,
};
use reqwest::{
    Client,
    dns::Resolve,
};
use std::sync::Arc;
use tokio::sync::OnceCell;

#[derive(Debug, Clone)]
pub(super) struct ClientPair {
    pub(super) follow_redirects: Client,
    pub(super) no_redirects: Client,
}

impl ClientPair {
    pub(super) fn select(&self, follow_redirects: bool) -> &Client {
        if follow_redirects { &self.follow_redirects } else { &self.no_redirects }
    }
}

/// The redirect and content-decoding variants of one TLS configuration.
#[derive(Debug)]
pub(super) struct ClientSet {
    decoding: OnceCell<ClientPair>,
    archive: OnceCell<ClientPair>,
    client_build: Option<ClientSetBuild>,
}

impl ClientSet {
    pub(super) fn lazy(inputs: &Arc<OwnedClientInputs>, tls: Arc<TlsConfig>) -> Self {
        Self {
            decoding: OnceCell::new(),
            archive: OnceCell::new(),
            client_build: Some(ClientSetBuild { inputs: Arc::clone(inputs), tls }),
        }
    }

    pub(super) fn build(
        inputs: &Arc<OwnedClientInputs>,
        tls: Arc<TlsConfig>,
    ) -> Result<Self, TlsError> {
        let set = Self::lazy(inputs, tls);
        let decoding = set.build_pair(true)?;
        Ok(Self { decoding: OnceCell::from(decoding), ..set })
    }

    pub(super) fn with_archive(decoding: ClientPair, archive: ClientPair) -> Self {
        Self {
            decoding: OnceCell::from(decoding),
            archive: OnceCell::from(archive),
            client_build: None,
        }
    }

    pub(super) fn default_client(&self) -> &Client {
        &self.decoding
            .get()
            .expect("the default decoding clients are built at initialization")
            .follow_redirects
    }

    pub(super) async fn select(&self, variant: ClientVariant) -> Result<&Client, TlsError> {
        let cell = if variant.decode_content { &self.decoding } else { &self.archive };
        let pair =
            cell.get_or_try_init(|| async { self.build_pair(variant.decode_content) }).await?;
        Ok(pair.select(!variant.forbid_redirects))
    }

    fn build_pair(&self, decode_content: bool) -> Result<ClientPair, TlsError> {
        self.client_build
            .as_ref()
            .expect("prebuilt client sets contain both pairs")
            .build_pair(decode_content)
    }
}

/// What building a [`ClientSet`]'s clients needs, owned so it outlives the
/// construction of the [`super::ThrottledClient`].
pub(super) struct ClientSetBuild {
    pub(super) inputs: Arc<OwnedClientInputs>,
    pub(super) tls: Arc<TlsConfig>,
}

impl std::fmt::Debug for ClientSetBuild {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("ClientSetBuild").finish_non_exhaustive()
    }
}

impl ClientSetBuild {
    fn build_pair(&self, decode_content: bool) -> Result<ClientPair, TlsError> {
        let inputs = self.inputs.borrowed(&self.tls);
        let build = |forbid_redirects| {
            build_client_with_root_fallback(
                &inputs,
                &self.tls,
                ClientVariant { forbid_redirects, decode_content },
            )
        };
        Ok(ClientPair { follow_redirects: build(false)?, no_redirects: build(true)? })
    }
}

/// An owned [`ClientBuildInputs`].
pub(super) struct OwnedClientInputs {
    pub(super) settings: NetworkSettings,
    pub(super) https: Option<reqwest::Url>,
    pub(super) http: Option<reqwest::Url>,
    pub(super) no_proxy: Arc<NoProxyMatcher>,
    pub(super) extra_ca_certs: Vec<reqwest::Certificate>,
    pub(super) redirect_guard: Option<RedirectGuard>,
    pub(super) redirect_tls: Option<Arc<crate::redirect_guard::RedirectTls>>,
    pub(super) dns_resolver: Arc<dyn Resolve>,
}

impl OwnedClientInputs {
    pub(super) fn borrowed(&self, tls: &Arc<TlsConfig>) -> ClientBuildInputs<'_> {
        ClientBuildInputs {
            settings: &self.settings,
            https: self.https.clone(),
            http: self.http.clone(),
            no_proxy: Arc::clone(&self.no_proxy),
            extra_ca_certs: self.extra_ca_certs.clone(),
            redirect_guard: self.redirect_guard.as_ref(),
            redirect_tls: self.redirect_tls
                .as_ref()
                .map(|routes| routes.guard_for(tls)),
            dns_resolver: Arc::clone(&self.dns_resolver),
        }
    }
}
