use super::{
    super::TarLimits,
    extract_gzipped_tarball,
    stream_extract_gzipped_tarball,
    tar_resources::sha512,
    tempdir_with_leaked_path,
};
use std::{
    collections::BTreeMap,
    fs,
    path::Path,
};

#[test]
fn eager_and_streaming_extraction_match_npm_fixtures() {
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/npm-compat");
    let snapshots: BTreeMap<String, BTreeMap<String, String>> =
        serde_json::from_slice(&fs::read(directory.join("files.json")).unwrap()).unwrap();
    assert!(!snapshots.is_empty());

    for (name, expected) in snapshots {
        let data = fs::read(directory.join(&name)).unwrap();
        for streaming in [false, true] {
            let (_keep, store) = tempdir_with_leaked_path();
            let result = if streaming {
                stream_extract_gzipped_tarball(&data, TarLimits::default(), store, None)
            } else {
                extract_gzipped_tarball(&data, None, TarLimits::default(), store, None)
            };
            if name == "multiline-comment.tgz" {
                let error = result.unwrap_err();
                assert!(
                    error.to_string().contains("malformed PAX extended header record"),
                    "{name} (streaming={streaming}): {error}",
                );
                continue;
            }
            let (files, _) =
                result.unwrap_or_else(|error| panic!("{name} (streaming={streaming}): {error}"));
            let actual: BTreeMap<_, _> = files
                .into_iter()
                .map(|(path, file)| (path, sha512(&fs::read(file).unwrap()).to_string()))
                .collect();
            assert_eq!(actual, expected, "{name} (streaming={streaming})");
        }
    }
}
