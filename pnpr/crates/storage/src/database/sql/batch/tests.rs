use super::{
    Batch,
    Retired,
};
use crate::database::sql::{
    PackageKey,
    adapter::Adapter,
    schema,
    sqlite::SqliteAdapter,
};
use pnpr_package_name::Ecosystem;
use std::sync::Arc;
use tempfile::TempDir;

fn open_adapter() -> (TempDir, SqliteAdapter) {
    let dir = TempDir::new().unwrap();
    let adapter = SqliteAdapter::open(&dir.path().join("metadata.sqlite")).unwrap();
    assert!(schema::prepare_adapter_with_steps(&adapter, schema::STEPS).unwrap().is_none());
    (dir, adapter)
}

fn package_key(namespace: &Arc<str>, name: &str) -> PackageKey {
    PackageKey {
        namespace: Arc::clone(namespace),
        ecosystem: Ecosystem::Npm,
        name: name.to_string(),
    }
}

#[test]
fn touch_deduplicates_and_preserves_insertion_order() {
    let (_dir, adapter) = open_adapter();
    let namespace: Arc<str> = Arc::from("acme");
    let first = package_key(&namespace, "pkg-c");
    let second = package_key(&namespace, "pkg-a");
    let third = package_key(&namespace, "pkg-b");

    adapter
        .write(&mut |connection| {
            connection.execute(
                "INSERT INTO cdn_subscriptions (singleton, target) VALUES (1, 'example')",
                &[],
            )?;
            let (mut batch, _) = Batch::begin_with(connection, "acme", Retired::Allowed, &[])?;
            assert!(!batch.changed_anything());

            batch.touch(&first);
            batch.touch(&second);
            batch.touch(&first);
            batch.touch(&third);
            batch.touch(&second);

            assert!(batch.changed_anything());
            let touched_names: Vec<&str> = batch.touched
                .iter()
                .map(|key| key.name.as_str())
                .collect();
            assert_eq!(touched_names, ["pkg-c", "pkg-a", "pkg-b"]);
            assert_eq!(batch.finish()?, Some(1));

            let queued: Vec<String> = connection
                .query("SELECT package FROM cdn_purge_queue ORDER BY generation", &[])?
                .into_iter()
                .map(|mut row| row.get(0))
                .collect::<pnpr_error::Result<_>>()?;
            assert_eq!(queued, ["pkg-c", "pkg-a", "pkg-b"]);
            Ok(())
        })
        .unwrap();
}

#[test]
fn touch_handles_large_batch() {
    let (_dir, adapter) = open_adapter();
    let namespace: Arc<str> = Arc::from("acme");
    let count = 5_000usize;
    let keys: Vec<PackageKey> = (0..count)
        .map(|index| package_key(&namespace, &format!("pkg-{index:04}")))
        .collect();

    adapter
        .write(&mut |connection| {
            let (mut batch, _) = Batch::begin_with(connection, "acme", Retired::Allowed, &[])?;
            for key in &keys {
                batch.touch(key);
            }
            for key in keys.iter().step_by(2) {
                batch.touch(key);
            }
            assert_eq!(batch.touched.len(), count);
            assert_eq!(batch.touched.get_index(0).unwrap().name, "pkg-0000");
            assert_eq!(
                batch.touched
                    .get_index(count - 1)
                    .unwrap()
                    .name,
                "pkg-4999",
            );
            Ok(())
        })
        .unwrap();
}
