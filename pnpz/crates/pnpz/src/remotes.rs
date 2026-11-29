//! The services pnpz downloads from.

use crate::{
    binary_cache::BinaryCache,
    catalog::Catalog,
};
use pnpm_network::ThrottledClient;
use pnpz_nix_store::TrustedKey;
use std::sync::Arc;

pub struct Remotes {
    /// Names the nixpkgs build of a package.
    pub catalog: Catalog,
    /// Holds the store paths nixpkgs built.
    pub cache: BinaryCache,
    /// Downloads the archives a manifest names. See [`crate::archive`].
    pub client: Arc<ThrottledClient>,
}

impl Remotes {
    #[must_use]
    pub fn new(catalog_url: &str, cache_url: &str, trusted_keys: Vec<TrustedKey>) -> Self {
        let client = Arc::new(ThrottledClient::default());
        Self {
            catalog: Catalog::new(Arc::clone(&client), catalog_url),
            cache: BinaryCache::new(Arc::clone(&client), cache_url, trusted_keys),
            client,
        }
    }
}
