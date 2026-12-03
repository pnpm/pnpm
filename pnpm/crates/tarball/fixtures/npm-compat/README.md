# Package extraction fixtures

`files.json` records the installed paths and SHA-512 digests from npm. The Rust tarball tests compare eager and streaming extraction with that snapshot. The multiline comment has an explicit pnpm rejection expectation in the Rust test.

The archives contain a synthetic manifest and a text file. `pack.py` builds them with npm pack, GNU tar, and Python's PAX writer. The PAX fixtures put a path override after the metadata record. The binary attribute uses the raw and base64 encodings written by macOS archive tools.

With the npm version pinned in `reference.mjs` on PATH, run the following from this directory:

```sh
python3 pack.py                 # rebuild the inputs on Linux when changing a fixture
node reference.mjs             # check the committed archives against npm
node reference.mjs --update    # write reference results for review
```

The reference installs each archive in a fresh project offline with scripts disabled. When updating the reference version, keep the input archives fixed and review the snapshot diff.
