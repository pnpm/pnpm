//! Reads the body of an HTTP response from blocking code, so that a download
//! is hashed, decompressed, or unpacked while it arrives.

use bytes::{
    Buf as _,
    Bytes,
};
use futures_util::StreamExt as _;
use std::io::{
    self,
    Read,
};
use tokio::sync::mpsc::{
    self,
    Receiver,
};

/// How many chunks may wait for the thread that reads them.
const CHUNK_BACKLOG: usize = 16;

/// The chunks of a response body as a blocking reader.
pub(crate) struct BodyReader {
    chunks: Receiver<io::Result<Bytes>>,
    current: Bytes,
}

impl Read for BodyReader {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        while self.current.is_empty() {
            match self.chunks.blocking_recv() {
                Some(chunk) => self.current = chunk?,
                None => return Ok(0),
            }
        }
        let len = buffer.len().min(self.current.len());
        self.current.copy_to_slice(&mut buffer[..len]);
        Ok(len)
    }
}

/// Runs `consume` on a blocking thread with the body of `response` as its
/// reader, and returns what it returns.
///
/// The download stops when `consume` returns without reading to the end.
pub(crate) async fn consume_body<Output: Send + 'static>(
    response: reqwest::Response,
    consume: impl FnOnce(BodyReader) -> Output + Send + 'static,
) -> Output {
    let (sender, chunks) = mpsc::channel(CHUNK_BACKLOG);
    let consuming =
        tokio::task::spawn_blocking(move || consume(BodyReader { chunks, current: Bytes::new() }));
    let mut body = response.bytes_stream();
    while let Some(chunk) = body.next().await {
        if sender
            .send(chunk.map_err(io::Error::other))
            .await
            .is_err()
        {
            break;
        }
    }
    drop(sender);
    consuming.await.expect("the consuming thread does not panic")
}
