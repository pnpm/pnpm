/**
 * Node.js release keys whose private key may be in the wrong hands, by
 * fingerprint. Each maps to the SHA-256 digests of the `SHASUMS256.txt` files
 * that the key signed while it was safe. No other signature by the key counts.
 *
 * The signature date cannot replace this list, because whoever holds the key
 * chooses the date. `nodejs/release-keys` keeps a compromised key in its
 * `keys.list`, so a refresh of the bundled keys does not remove it.
 */
export const COMPROMISED_NODE_RELEASE_KEYS: Readonly<Record<string, readonly string[]>> = {
  // Revoked on 2026-12-09, see https://github.com/nodejs/release-keys/pull/60.
  // Each digest is of a file whose rows match the release post in
  // nodejs/nodejs.org as committed before that date.
  CC68F5A3106FF448322E48ED27F5E38D5B0A215F: [
    'a5d654503be93f33da0f0877c59d21262cf59365f7fa066ac258a74aaa11bc0e', // v20.13.0
    'e25d7bced722d7b0d1f589b6768733eacf6f9a1bc21f6f03bc643e1791253c16', // v20.13.1
    '46d37b49b64fa74a5e7d1dbae104c7ee6dd25529e72ba22f111f9c0071a5eea7', // v20.14.0
    'cdf1f59c645bd36d5d77197673887db10f4a5bc41182feb3b08e65951f03a46f', // v20.15.0
    '5358218ef19083960f5373b88e1a85f44bccf902ad16ff50eee13e3b8c9cf668', // v20.16.0
    'c949f1775eb9eb7cd8c2ab4172fbce5437069c4f4fcd6360f8f90cf278849dc5', // v20.17.0
    '74f47c6be3c28525ee7c04d785314e82c80c08696db15b8bf7e978b3eba7080f', // v20.18.1
    '72dc51933b18d36c2e2be5cae0bf0741e61118ad3d97568b817882de1ef65337', // v20.18.3
    '5af768d268e09e75c7a4a5cbd6e1c1ae93d211a71a9100f8d46666ecd1a3e61d', // v20.19.0
    '0f51e2f7af51a5224bff57045aa47ae14d148932a37f3150c71071314cbf7de7', // v20.19.3
    'c3173406d6a3b75dca2480fe763a5a8427643d5bf381dc26e2749909b6a8a71d', // v20.19.5
    'c023030edf75df654b4d2bdbf33e99bbe71d6e35cf0558f05521b0189f544032', // v20.19.6
    '7fde9276fbbd072cc4589c2dfe0c559536903ff18a03b8d8d07aae77b9b9f349', // v20.20.0
    '5016bb93cf8663a5409d6fffd04272fa72cc75043bc56ab77dbbdfce7beb7760', // v20.20.1
    'c6f74825d6ddf350ef06600c67fec6ea2f7996cf438a78c3cb2a89b29d4320ed', // v20.20.2
    '782c13291346fa7b5ac3ce3d6f0a466a1c9c317a30471a3f65f9ab7f6f7156c0', // v22.22.0
    'b4e0a68b3fd205e27a000f5722d7932cf31c1e0b6b3d9101bcb153abfd5d8023', // v22.22.1
    'b99296390cb403042da79c14d81e681076a9ac03af062d13f840dadc4ec751b3', // v22.22.3
    '778ac5b2fcdbd68d9c0ae9f4310674faa3af0910bd0d18e7f6597787c40a3e39', // v22.23.2
    '4b024d007e6cf2c83498df036c5f08b82ea31019589d3de4b165335be3b8c994', // v23.6.0
    '10002931019dcfc77706da05664dc133bdffba06c3bf3571102a7b37cb58f15c', // v24.13.0
  ],
}
