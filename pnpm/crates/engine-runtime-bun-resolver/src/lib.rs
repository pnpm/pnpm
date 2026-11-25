//! Resolves `bun@runtime:<spec>` dependencies. Same shape as the
//! [`pnpm_engine_runtime_deno_resolver`](https://docs.rs/pnpm-engine-runtime-deno-resolver)
//! crate: version selection delegates to the npm resolver, and asset
//! enumeration walks the GitHub Release `SHASUMS256.txt.asc`, the
//! checksum list Bun clearsigns, once its signature verifies. Bun's
//! asset names are simpler (one zip per `(platform, arch)` with an
//! optional `-musl` suffix) so the signed list alone has every
//! integrity needed without per-asset SHA256 sidecar requests.

#[cfg(target_family = "wasm")]
extern crate pnpm_http as reqwest;

pub use bun_resolver::{
    BunResolver,
    BunResolverError,
};
pub use read_bun_assets::ReadBunAssetsError;

mod bun_resolver;
mod read_bun_assets;
