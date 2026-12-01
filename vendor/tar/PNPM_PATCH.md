# Local tar patches

Source: crates.io `tar` 0.4.46, repository https://github.com/composefs/tar-rs.
Upstream revision: `fc459c149f83bf4daceaa52e17d351989002e1a9`.
The original MIT and Apache-2.0 licenses are retained.
Upstream GitHub workflow and dependency-update configuration is omitted.

`Cargo.toml` also caps `filetime` below 0.2.30; the comment there says why and when to drop the cap.

## Metadata bound

`Archive::set_max_metadata_size(Option<u64>)` makes raw and logical entry
iteration check GNU long-name, GNU long-link, and PAX payload sizes before
buffering them. The default remains unrestricted for compatibility.

Remove this patch when upstream provides an equivalent metadata bound.

## Agreement with node-tar

`src/agreement.rs` reads header shapes that node-tar, the reader npm, Yarn,
and Bun use, would read differently from this crate, or rejects them. Each
item there documents the shape it covers. Entry iteration calls them from
`src/archive.rs` and `Header::entry_size`.
Upstream tests that build the rejected shapes now fail on purpose.
`Archive::set_read_like_node_tar(true)` reads these shapes as node-tar does:

- a checksum, size, name, link name, or ustar prefix field, decoded with
  node-tar's rules,
- a block node-tar cannot read as a header, skipped,
- a single zero block, followed by more headers,
- two zero blocks with only blocks node-tar cannot decode between them, as
  the end of the archive,
- a sized directory,
- a repeated PAX key,
- single-line binary filesystem attributes, which pnpm skips.

The [package extraction fixtures](../../pnpm/crates/tarball/fixtures/npm-compat) compare installed files with npm.

An old GNU `N` header is read as a GNU long name.

`EntryType::is_file` also counts contiguous files, which node-tar extracts as
regular files.

`Archive::ended_at_end_marker` reports whether iteration stopped at two zero
blocks. A reader that decodes only the first gzip member uses it to find a
tar that goes on into the next member.

Keep this patch for as long as pnpm reads npm packages with this crate.
