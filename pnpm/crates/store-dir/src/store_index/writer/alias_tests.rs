//! Messages that name a row by its alias.

use super::{
    WriteErrorPolicy,
    WriteMsg,
    flush_batch,
};
use crate::store_index::{
    PackageFilesIndex,
    SideEffectsDiff,
    StoreIndex,
    StoreIndexFormat,
    tests::sample_index,
};
use pretty_assertions::assert_eq;
use std::{
    collections::HashMap,
    sync::mpsc::sync_channel,
};
use tempfile::{
    TempDir,
    tempdir,
};

const ROW_KEY: &str = "sha512-tgz\tacme@1.0.0";
const ALIAS: &str = "sha512-tar\tacme@1.0.0";
const CACHE_KEY: &str = "test-engine";
const CHANNEL: &str = "test-channel";

/// How the messages reach the writer.
#[derive(Debug, Clone, Copy)]
enum Batching {
    Together,
    OneByOne,
}

fn for_each_setup(check: impl Fn(StoreIndex, Batching)) {
    for format in [StoreIndexFormat::Sqlite, StoreIndexFormat::Files] {
        for batching in [Batching::Together, Batching::OneByOne] {
            eprintln!("format: {format:?}, batching: {batching:?}");
            let (_dir, index) = open_index(format);
            check(index, batching);
        }
    }
}

fn open_index(format: StoreIndexFormat) -> (TempDir, StoreIndex) {
    let dir = tempdir().unwrap();
    StoreIndex::apply_format(dir.path(), format).unwrap();
    let index = StoreIndex::open(dir.path()).unwrap();
    (dir, index)
}

fn write(index: &mut StoreIndex, batching: Batching, messages: Vec<WriteMsg>) {
    let batches: Vec<Vec<WriteMsg>> = match batching {
        Batching::Together => vec![messages],
        Batching::OneByOne => messages
            .into_iter()
            .map(|message| vec![message])
            .collect(),
    };
    for mut batch in batches {
        flush_batch(index, &mut batch, WriteErrorPolicy::Return).unwrap();
    }
}

fn replace_with_alias(value: PackageFilesIndex) -> WriteMsg {
    WriteMsg::Replace { key: ROW_KEY.to_string(), value, alias: Some(ALIAS.to_string()) }
}

fn built_row() -> PackageFilesIndex {
    let mut row = sample_index();
    row.side_effects = Some(HashMap::from([(CACHE_KEY.to_string(), deletion())]));
    row
}

fn deletion() -> SideEffectsDiff {
    SideEffectsDiff {
        added: None,
        deleted: Some(vec!["stale.js".to_string()]),
        remote_origin: None,
    }
}

/// The only row in `index`, which is the one at [`ROW_KEY`].
fn only_row(index: &StoreIndex) -> PackageFilesIndex {
    assert_eq!(index.get_row(ALIAS).unwrap(), None, "the alias must not get a row of its own");
    assert_eq!(
        index
            .alias_target(ALIAS)
            .unwrap()
            .as_deref(),
        Some(ROW_KEY),
    );
    index.get(ROW_KEY).unwrap().unwrap()
}

#[test]
fn side_effects_named_by_an_alias_are_recorded_on_its_row() {
    for_each_setup(|mut index, batching| {
        let (response, diff) = sync_channel(1);
        write(
            &mut index,
            batching,
            vec![
                replace_with_alias(sample_index()),
                WriteMsg::SideEffectsUpload {
                    key: ALIAS.to_string(),
                    cache_key: CACHE_KEY.to_string(),
                    current_files: HashMap::new(),
                    response: Some(response),
                },
                WriteMsg::RemoteSideEffects {
                    key: ALIAS.to_string(),
                    cache_key: "remote-engine".to_string(),
                    diff: deletion(),
                },
                WriteMsg::QuarantineRemoteSideEffects {
                    key: ALIAS.to_string(),
                    channel: CHANNEL.to_string(),
                    envelope_digest: "digest".to_string(),
                },
            ],
        );
        let uploaded = diff
            .recv()
            .unwrap()
            .expect("the upload finds its base row");

        let mut expected = sample_index();
        expected.side_effects = Some(HashMap::from([
            (CACHE_KEY.to_string(), uploaded),
            ("remote-engine".to_string(), deletion()),
        ]));
        expected.remote_side_effects_quarantine =
            Some(HashMap::from([(CHANNEL.to_string(), vec!["digest".to_string()])]));
        assert_eq!(only_row(&index), expected);
    });
}

#[test]
fn file_paths_are_read_through_an_alias() {
    for_each_setup(|mut index, batching| {
        let (response, paths) = sync_channel(1);
        write(
            &mut index,
            batching,
            vec![
                replace_with_alias(sample_index()),
                WriteMsg::ReadFilePaths { key: ALIAS.to_string(), response },
            ],
        );
        let mut paths = paths
            .recv()
            .unwrap()
            .expect("the alias names a row");
        paths.sort();
        let mut expected: Vec<String> = sample_index().files.into_keys().collect();
        expected.sort();
        assert_eq!(paths, expected);
    });
}

#[test]
fn invalidation_through_an_alias_clears_its_row() {
    for_each_setup(|mut index, batching| {
        let (response, result) = sync_channel(1);
        write(
            &mut index,
            batching,
            vec![
                replace_with_alias(built_row()),
                WriteMsg::InvalidateSideEffects {
                    key: ALIAS.to_string(),
                    cache_key: CACHE_KEY.to_string(),
                    response,
                },
            ],
        );
        result.recv().unwrap().unwrap();
        assert_eq!(only_row(&index), sample_index());
    });
}

#[test]
fn a_stored_alias_names_a_row_pending_in_the_batch() {
    for format in [StoreIndexFormat::Sqlite, StoreIndexFormat::Files] {
        let (_dir, mut index) = open_index(format);
        write(&mut index, Batching::Together, vec![replace_with_alias(sample_index())]);
        let replacement = || {
            let mut row = sample_index();
            row.requires_build = Some(true);
            row
        };
        write(
            &mut index,
            Batching::Together,
            vec![
                WriteMsg::Replace { key: ROW_KEY.to_string(), value: replacement(), alias: None },
                WriteMsg::RemoteSideEffects {
                    key: ALIAS.to_string(),
                    cache_key: CACHE_KEY.to_string(),
                    diff: deletion(),
                },
            ],
        );
        let mut expected = replacement();
        expected.side_effects = built_row().side_effects;
        assert_eq!(only_row(&index), expected);
    }
}

#[test]
fn a_queued_alias_wins_over_the_stored_one() {
    let (_dir, mut index) = open_index(StoreIndexFormat::Sqlite);
    index
        .set("old-target", &sample_index())
        .unwrap();
    index
        .set_aliases(&[(ALIAS.to_string(), "old-target".to_string())])
        .unwrap();
    index
        .set(ROW_KEY, &sample_index())
        .unwrap();
    write(
        &mut index,
        Batching::Together,
        vec![
            WriteMsg::Alias { alias: ALIAS.to_string(), target: ROW_KEY.to_string() },
            WriteMsg::RemoteSideEffects {
                key: ALIAS.to_string(),
                cache_key: CACHE_KEY.to_string(),
                diff: deletion(),
            },
        ],
    );
    assert_eq!(only_row(&index), built_row());
    assert_eq!(index.get("old-target").unwrap(), Some(sample_index()));
}

/// Readers prefer such a row, so a mutation has to land on it.
#[test]
fn a_row_of_its_own_wins_over_an_alias() {
    for_each_setup(|mut index, batching| {
        index
            .set(ALIAS, &sample_index())
            .unwrap();
        write(
            &mut index,
            batching,
            vec![
                replace_with_alias(sample_index()),
                WriteMsg::RemoteSideEffects {
                    key: ALIAS.to_string(),
                    cache_key: CACHE_KEY.to_string(),
                    diff: deletion(),
                },
            ],
        );
        assert_eq!(index.get(ALIAS).unwrap(), Some(built_row()));
        assert_eq!(index.get(ROW_KEY).unwrap(), Some(sample_index()));
    });
}

#[test]
fn an_alias_of_an_alias_names_no_row() {
    for_each_setup(|mut index, batching| {
        index.set("row", &built_row()).unwrap();
        index
            .set_aliases(&[
                (ALIAS.to_string(), ROW_KEY.to_string()),
                (ROW_KEY.to_string(), "row".to_string()),
            ])
            .unwrap();
        assert_eq!(index.get(ALIAS).unwrap(), None);
        let (paths_response, paths) = sync_channel(1);
        let (response, result) = sync_channel(1);
        write(
            &mut index,
            batching,
            vec![
                WriteMsg::ReadFilePaths { key: ALIAS.to_string(), response: paths_response },
                WriteMsg::InvalidateSideEffects {
                    key: ALIAS.to_string(),
                    cache_key: CACHE_KEY.to_string(),
                    response,
                },
                WriteMsg::RemoteSideEffects {
                    key: ALIAS.to_string(),
                    cache_key: "remote-engine".to_string(),
                    diff: deletion(),
                },
            ],
        );
        assert_eq!(paths.recv().unwrap(), None);
        result.recv().unwrap().unwrap();
        assert_eq!(index.get_row(ALIAS).unwrap(), None);
        assert_eq!(index.get_row(ROW_KEY).unwrap(), None);
        assert_eq!(index.get_row("row").unwrap(), Some(built_row()));
    });
}

#[test]
fn an_invalidation_outlives_a_failed_flush_of_its_batch() {
    let (_dir, mut index) = open_index(StoreIndexFormat::Sqlite);
    index
        .set("old-target", &built_row())
        .unwrap();
    index
        .set_aliases(&[(ALIAS.to_string(), "old-target".to_string())])
        .unwrap();
    index
        .sqlite_conn()
        .execute_batch(
            "CREATE TRIGGER fail_write BEFORE INSERT ON package_index WHEN NEW.key = 'rejected'
             BEGIN SELECT RAISE(FAIL, 'injected write failure'); END",
        )
        .unwrap();
    let (response, result) = sync_channel(1);
    let mut batch = vec![
        replace_with_alias(built_row()),
        WriteMsg::InvalidateSideEffects {
            key: ALIAS.to_string(),
            cache_key: CACHE_KEY.to_string(),
            response,
        },
        WriteMsg::Replace { key: "rejected".to_string(), value: sample_index(), alias: None },
    ];
    flush_batch(&mut index, &mut batch, WriteErrorPolicy::Return).unwrap_err();
    result.recv().unwrap().unwrap();
    assert_eq!(index.get(ALIAS).unwrap(), Some(sample_index()));
}
