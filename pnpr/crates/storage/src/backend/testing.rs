//! Reading records in tests.

use super::RecordReader;

/// Every byte of `reader`, read on a blocking thread as a publish reads it.
pub(crate) async fn read_record_to_end(mut reader: RecordReader) -> Vec<u8> {
    tokio::task::spawn_blocking(move || {
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).unwrap();
        bytes
    })
    .await
    .unwrap()
}
