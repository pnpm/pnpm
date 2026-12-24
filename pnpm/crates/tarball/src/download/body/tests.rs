use super::{
    BodyProgress,
    BufferBody,
    Buffered,
    CHUNKED_PREFIX,
    buffer_body,
};
use crate::extract::STREAM_EXTRACT_COMPRESSED_THRESHOLD;
use bytes::Bytes;
use futures_util::{
    FutureExt,
    stream,
};
use pnpm_network::ThrottledClient;
use pnpm_reporter::SilentReporter;
use std::pin::pin;
use tokio::sync::{
    Semaphore,
    SemaphorePermit,
};

async fn buffer(
    budget: &Semaphore,
    expected_size: Option<u64>,
    chunks: Vec<Bytes>,
) -> (Buffered, SemaphorePermit<'_>) {
    buffer_body::<SilentReporter, _>(
        budget,
        BufferBody {
            stream: &mut stream::iter(chunks.into_iter().map(Ok)),
            progress: &mut BodyProgress::new(expected_size, "fixture"),
            expected_size,
            package_url: "https://registry.example/fixture.tgz",
            http_client: &ThrottledClient::default(),
        },
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn completed_bodies_count_against_the_budget_until_extraction() {
    let budget = Semaphore::new(8);
    let first = buffer(&budget, Some(5), vec![Bytes::from_static(b"first")]).await;
    let second = buffer(&budget, Some(3), vec![Bytes::from_static(b"two")]).await;
    assert_eq!(budget.available_permits(), 0);

    let next = buffer(&budget, Some(4), vec![Bytes::from_static(b"next")]);
    let mut next = pin!(next);
    assert!(next.as_mut().now_or_never().is_none());
    drop(second);
    assert!(next.as_mut().now_or_never().is_none());
    drop(first);
    let (Buffered::Complete(bytes), _permit) = next.now_or_never().unwrap() else {
        panic!("small body should fit");
    };
    assert_eq!(bytes, b"next");
    assert_eq!(budget.available_permits(), 4);
}

#[tokio::test]
async fn growing_bodies_release_the_prefix_before_waiting_for_more_capacity() {
    let budget = Semaphore::new(STREAM_EXTRACT_COMPRESSED_THRESHOLD);
    for expected_size in [None, Some(CHUNKED_PREFIX as u64)] {
        let blocker = budget.acquire().await.unwrap();
        let chunks = vec![Bytes::from(vec![1; CHUNKED_PREFIX]), Bytes::from_static(b"x")];
        let growing = buffer(&budget, expected_size, chunks);
        let mut growing = pin!(growing);
        assert!(
            growing
                .as_mut()
                .now_or_never()
                .is_none(),
        );
        drop(blocker);
        let (Buffered::Complete(bytes), permit) = growing.now_or_never().unwrap() else {
            panic!("body should fit after the reservation grows");
        };
        assert_eq!(bytes.len(), CHUNKED_PREFIX + 1);
        assert_eq!(bytes.last(), Some(&b'x'));
        assert_eq!(permit.num_permits(), bytes.capacity());
    }
}

#[tokio::test]
async fn cancelling_a_body_read_returns_its_bounded_reservation() {
    let budget = Semaphore::new(STREAM_EXTRACT_COMPRESSED_THRESHOLD);
    {
        let mut stream = stream::pending();
        let mut progress = BodyProgress::new(Some(u64::MAX), "fixture");
        let client = ThrottledClient::default();
        let read = buffer_body::<SilentReporter, _>(
            &budget,
            BufferBody {
                stream: &mut stream,
                progress: &mut progress,
                expected_size: Some(u64::MAX),
                package_url: "https://registry.example/fixture.tgz",
                http_client: &client,
            },
        );
        let mut read = pin!(read);
        assert!(read.as_mut().now_or_never().is_none());
        assert_eq!(budget.available_permits(), 0);
    }
    assert_eq!(budget.available_permits(), STREAM_EXTRACT_COMPRESSED_THRESHOLD);
}
