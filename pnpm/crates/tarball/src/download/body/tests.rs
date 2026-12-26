use super::{
    BodyProgress,
    BufferBody,
    Buffered,
    buffer_body,
};
use crate::{
    TarLimits,
    archive_integrity::ArchiveVerification,
    content_coding::ContentCoding,
    download::fetch::TarballDownload,
    extract::{
        STREAM_EXTRACT_COMPRESSED_THRESHOLD,
        body_chunk_channel,
        streaming::ChannelBytesReader,
    },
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
    io::{
        self,
        Read,
    },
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
async fn chunked_body_waits_before_reading_and_refunds_spare_capacity_at_eof() {
    static BUDGET: Semaphore = Semaphore::const_new(STREAM_EXTRACT_COMPRESSED_THRESHOLD);
    let blocker = BUDGET.acquire().await.unwrap();
    let polled = Cell::new(false);
    let chunks = [Bytes::from_static(b"first"), Bytes::from_static(b"second")];
    let body = chunks
        .into_iter()
        .inspect(|_| {
            polled.set(true);
            assert_eq!(BUDGET.available_permits(), 0);
        });
    let read = buffer(&BUDGET, None, body);
    let mut read = pin!(read);
    assert!(read.as_mut().now_or_never().is_none());
    assert!(!polled.get());
    drop(blocker);
    let Buffered::Complete(buffer) = read.now_or_never().unwrap() else {
        panic!("small body should fit");
    };
    assert_eq!(buffer.bytes, b"firstsecond");
    assert_eq!(
        STREAM_EXTRACT_COMPRESSED_THRESHOLD - BUDGET.available_permits(),
        buffer.bytes.capacity(),
    );
}

#[tokio::test]
async fn understated_length_hands_off_the_excess_chunk_without_growing_the_buffer() {
    static BUDGET: Semaphore = Semaphore::const_new(5);
    let chunks = [Bytes::from_static(b"first"), Bytes::from_static(b"second")];
    let Buffered::Overflowed(prefix) = buffer(&BUDGET, Some(5), chunks).await else {
        panic!("body outgrew its reservation");
    };
    assert_eq!(prefix.concat(), b"firstsecond");
    assert_eq!(BUDGET.available_permits(), 0);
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

#[test]
fn streaming_releases_the_reservation_when_the_reader_advances_past_the_prefix() {
    static BUDGET: Semaphore = Semaphore::const_new(STREAM_EXTRACT_COMPRESSED_THRESHOLD);
    let prefix_size = STREAM_EXTRACT_COMPRESSED_THRESHOLD - 1;
    let chunks = [Bytes::from(vec![1; prefix_size]), Bytes::from_static(b"x")];
    let read = buffer(&BUDGET, None, chunks);
    let Buffered::Overflowed(seed) = read.now_or_never().unwrap() else {
        panic!("body reached the streaming threshold");
    };
    let (sender, receiver) = body_chunk_channel();
    for chunk in seed {
        sender.try_send(Ok(chunk)).unwrap();
    }
    drop(sender);
    let mut reader = ChannelBytesReader::new(receiver);
    let mut prefix = reader.by_ref().take(prefix_size as u64);
    let consumed = io::copy(&mut prefix, &mut io::sink()).unwrap();
    assert_eq!(consumed, prefix_size as u64);
    assert_eq!(BUDGET.available_permits(), 0);

    let mut next = [0];
    reader.read_exact(&mut next).unwrap();
    assert_eq!(&next, b"x");
    assert_eq!(BUDGET.available_permits(), STREAM_EXTRACT_COMPRESSED_THRESHOLD);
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
