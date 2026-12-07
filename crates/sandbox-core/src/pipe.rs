use crate::result::StreamChunk;
use bytes::Bytes;
use std::sync::{Arc, Mutex};
use tokio::sync::broadcast;
use wasmtime_wasi::{HostOutputStream, StdoutStream, StreamResult, Subscribe};

#[derive(Debug, Default)]
struct PipeInner {
    buf: Vec<u8>,
    truncated: bool,
}

/// Shared handle to inspect captured output after execution completes.
#[derive(Debug, Clone)]
pub struct BoundedPipeHandle {
    inner: Arc<Mutex<PipeInner>>,
}

impl BoundedPipeHandle {
    pub fn take_utf8(&self) -> (String, bool) {
        let guard = self.inner.lock().unwrap();
        let text = String::from_utf8_lossy(&guard.buf).into_owned();
        (text, guard.truncated)
    }
}

/// Non-blocking bounded output pipe for guest stdout/stderr.
///
/// Drops bytes once `max_bytes` is reached (marking `truncated = true`) so an
/// abusive guest cannot exhaust host memory via stdout flooding. Optionally
/// forwards live UTF-8 chunks to an SSE broadcast channel.
#[derive(Clone)]
pub struct BoundedOutputPipe {
    stream_name: &'static str,
    max_bytes: usize,
    inner: Arc<Mutex<PipeInner>>,
    tx: Option<broadcast::Sender<StreamChunk>>,
}

impl BoundedOutputPipe {
    pub fn new(
        stream_name: &'static str,
        max_bytes: usize,
        tx: Option<broadcast::Sender<StreamChunk>>,
    ) -> (Self, BoundedPipeHandle) {
        let inner = Arc::new(Mutex::new(PipeInner::default()));
        let handle = BoundedPipeHandle {
            inner: Arc::clone(&inner),
        };
        let pipe = Self {
            stream_name,
            max_bytes,
            inner,
            tx,
        };
        (pipe, handle)
    }
}

impl StdoutStream for BoundedOutputPipe {
    fn stream(&self) -> Box<dyn HostOutputStream> {
        Box::new(self.clone())
    }

    fn isatty(&self) -> bool {
        false
    }
}

#[wasmtime_wasi::async_trait]
impl Subscribe for BoundedOutputPipe {
    async fn ready(&mut self) {}
}

impl HostOutputStream for BoundedOutputPipe {
    fn write(&mut self, bytes: Bytes) -> StreamResult<()> {
        let mut guard = self.inner.lock().unwrap();
        if guard.buf.len() >= self.max_bytes {
            guard.truncated = true;
            return Ok(());
        }

        let remaining = self.max_bytes - guard.buf.len();
        let to_take = bytes.len().min(remaining);
        if to_take < bytes.len() {
            guard.truncated = true;
        }
        let slice = &bytes[..to_take];
        guard.buf.extend_from_slice(slice);

        if let Some(ref tx) = self.tx {
            let _ = tx.send(StreamChunk {
                stream: self.stream_name.to_string(),
                data: String::from_utf8_lossy(slice).into_owned(),
            });
        }
        Ok(())
    }

    fn flush(&mut self) -> StreamResult<()> {
        Ok(())
    }

    fn check_write(&mut self) -> StreamResult<usize> {
        Ok(64 * 1024)
    }
}
