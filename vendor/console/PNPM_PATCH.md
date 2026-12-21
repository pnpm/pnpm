# Local console patches

Source: crates.io `console` 0.16.8, repository https://github.com/console-rs/console.
Upstream revision: `aeb87b8a3f2051d7c2ec296a4f1e103104142928`.
The original MIT license is retained.

## Cursor keys in application cursor key mode

`read_key` and `read_key_raw` on Unix decode SS3 sequences (`ESC O A` through
`ESC O F`) as the cursor keys, Home, and End. A terminal left in application
cursor key mode (DECCKM) sends these instead of the CSI forms. zsh's line
editor can leave the mode on when it runs a command.

Remove this patch when a release carries
https://github.com/console-rs/console/pull/283.
