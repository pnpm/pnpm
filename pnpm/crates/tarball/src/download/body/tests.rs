use super::{
    BodyProgress,
    BufferBody,
    Buffered,
    CHUNKED_PREFIX,
    buffer_body,
};
use crate::{
    TarLimits,
    archive_integrity::ArchiveVerification,
    content_coding::ContentCoding,
    download::fetch::TarballDownload,
    extract::STREAM_EXTRACT_COMPRESSED_THRESHOLD,
    post_download_concurrency,
    post_download_semaphore,
};
use bytes::Bytes;
use futures_util::{
    FutureExt,
    stream,
};
use pnpm_network::ThrottledClient;
use pnpm_reporter::SilentReporter;
use pnpm_store_dir::StoreDir;
use std::{
    cell::Cell,
    pin::pin,
};
use tokio::sync::{
    Semaphore,
    oneshot,
};

const URL: &str = "https://registry.example/fixture.tgz";

async fn buffer(
    budget: &'static Semaphore,
    expected_size: Option<u64>,
    chunks: impl IntoIterator<Item = Bytes, IntoIter: Unpin>,
) -> Buffered {
    buffer_body::<SilentReporter, _>(
        budget,
        BufferBody {
            stream: &mut stream::iter(chunks.into_iter().map(Ok)),
            progress: &mut BodyProgress::new(expected_size, "fixture"),
            expected_size,
            package_url: URL,
            http_client: &ThrottledClient::default(),
        },
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn completed_bodies_count_against_the_budget_while_waiting_for_extraction() {
    static BUDGET: Semaphore = Semaphore::const_new(8);
    let slots = u32::try_from(post_download_concurrency()).unwrap();
    let _blocker = post_download_semaphore().acquire_many(slots).await.unwrap();
    let first = buffer(&BUDGET, Some(5), [Bytes::from_static(b"first")]).await;
    let next = buffer(&BUDGET, Some(4), [Bytes::from_static(b"next")]);
    let mut next = pin!(next);
    let dir = tempfile::tempdir().unwrap();
    {
        let download = TarballDownload {
            http_client: &ThrottledClient::default(),
            package_url: URL,
            verification: &ArchiveVerification::default(),
            package_unpacked_size: None,
            tar_limits: TarLimits::default(),
            package_id: "fixture",
            store_dir: &StoreDir::from(dir.path().to_path_buf()),
            ignore_file_pattern: None,
        };
        let (network_slot, released) = oneshot::channel::<()>();
        let extraction = download.finish_body::<SilentReporter, _, _>(
            ContentCoding::Identity,
            first,
            stream::empty(),
            BodyProgress::new(Some(5), "fixture"),
            network_slot,
        );
        let mut extraction = pin!(extraction);
        assert!(
            extraction
                .as_mut()
                .now_or_never()
                .is_none(),
        );
        assert!(
            released
                .now_or_never()
                .unwrap()
                .is_err(),
        );
        assert!(next.as_mut().now_or_never().is_none());
    }
    let Buffered::Complete(buffer) = next.now_or_never().unwrap() else {
        panic!("small body should fit after the waiting extraction is cancelled");
    };
    assert_eq!(buffer.bytes, b"next");
    assert_eq!(BUDGET.available_permits(), 4);
}

#[tokio::test]
async fn growing_bodies_finish_reading_before_waiting_for_more_capacity() {
    static BUDGET: Semaphore = Semaphore::const_new(2 * CHUNKED_PREFIX);
    for expected_size in [None, Some(CHUNKED_PREFIX as u64)] {
        let blocker = BUDGET.acquire().await.unwrap();
        let eof = Cell::new(false);
        let chunks = [Bytes::from(vec![1; CHUNKED_PREFIX]), Bytes::from_static(b"x")];
        let body = chunks
            .into_iter()
            .chain(std::iter::from_fn(|| {
                eof.set(true);
                None
            }));
        let growing = buffer(&BUDGET, expected_size, body);
        let mut growing = pin!(growing);
        assert!(
            growing
                .as_mut()
                .now_or_never()
                .is_none(),
        );
        assert!(eof.get());
        drop(blocker);
        let Buffered::Complete(buffer) = growing.now_or_never().unwrap() else {
            panic!("body should fit after the reservation grows");
        };
        assert_eq!(buffer.bytes.len(), CHUNKED_PREFIX + 1);
        assert_eq!(buffer.bytes.last(), Some(&b'x'));
        assert_eq!(2 * CHUNKED_PREFIX - BUDGET.available_permits(), buffer.bytes.capacity());
    }
}

#[tokio::test]
async fn chunked_bodies_charge_retained_capacity_including_spare_bytes() {
    static BUDGET: Semaphore = Semaphore::const_new(STREAM_EXTRACT_COMPRESSED_THRESHOLD);
    for chunks in [
        vec![Bytes::from(vec![1; 200 * 1024]), Bytes::from(vec![2; 50 * 1024])],
        vec![Bytes::from(vec![1; 3 * 1024]); 4097],
    ] {
        let Buffered::Complete(buffer) = buffer(&BUDGET, None, chunks).await else {
            panic!("body is below the streaming threshold");
        };
        assert_eq!(
            STREAM_EXTRACT_COMPRESSED_THRESHOLD - BUDGET.available_permits(),
            buffer.bytes.capacity(),
        );
    }
}

#[tokio::test]
async fn streaming_releases_the_reservation_when_the_prefix_is_consumed() {
    static BUDGET: Semaphore = Semaphore::const_new(STREAM_EXTRACT_COMPRESSED_THRESHOLD);
    let size = STREAM_EXTRACT_COMPRESSED_THRESHOLD;
    let Buffered::Overflowed(prefix) = buffer(&BUDGET, None, [Bytes::from(vec![1; size])]).await
    else {
        panic!("body reached the streaming threshold");
    };
    assert_eq!(BUDGET.available_permits(), 0);
    drop(prefix);
    assert_eq!(BUDGET.available_permits(), size);
}

#[tokio::test]
async fn cancelling_a_body_read_returns_its_bounded_reservation() {
    static BUDGET: Semaphore = Semaphore::const_new(STREAM_EXTRACT_COMPRESSED_THRESHOLD);
    {
        let mut stream = stream::pending();
        let mut progress = BodyProgress::new(Some(u64::MAX), "fixture");
        let client = ThrottledClient::default();
        let read = buffer_body::<SilentReporter, _>(
            &BUDGET,
            BufferBody {
                stream: &mut stream,
                progress: &mut progress,
                expected_size: Some(u64::MAX),
                package_url: URL,
                http_client: &client,
            },
        );
        let mut read = pin!(read);
        assert!(read.as_mut().now_or_never().is_none());
        assert_eq!(BUDGET.available_permits(), 0);
    }
    assert_eq!(BUDGET.available_permits(), STREAM_EXTRACT_COMPRESSED_THRESHOLD);
}
