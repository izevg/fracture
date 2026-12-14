use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread::JoinHandle;
use std::time::Duration;

use crate::error::{CommandFailureKind, OsProxyError};

#[cfg(unix)]
const PIPE_POLL_SLICE_MS: libc::c_int = 50;
#[cfg(windows)]
const WINDOWS_PIPE_POLL_SLICE: Duration = Duration::from_millis(20);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PipeStream {
    Stdout,
    Stderr,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PipeExit {
    Cancelled,
    Eof,
    Error,
}

#[cfg(test)]
pub(super) struct ReaderMetrics {
    pub started: std::sync::atomic::AtomicUsize,
    pub active: std::sync::atomic::AtomicUsize,
    pub stdout_exit: std::sync::Mutex<Option<PipeExit>>,
    pub stderr_exit: std::sync::Mutex<Option<PipeExit>>,
}

#[cfg(test)]
thread_local! {
    pub(super) static TEST_READER_METRICS: std::cell::RefCell<Option<Arc<ReaderMetrics>>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
struct ActiveReaderGuard {
    metrics: Option<Arc<ReaderMetrics>>,
    stream: PipeStream,
}

#[cfg(test)]
impl ActiveReaderGuard {
    fn capture(stream: PipeStream) -> Self {
        let metrics = TEST_READER_METRICS.with(|slot| slot.borrow().clone());
        if let Some(ref metrics) = metrics {
            metrics.started.fetch_add(1, Ordering::SeqCst);
            metrics.active.fetch_add(1, Ordering::SeqCst);
        }
        Self { metrics, stream }
    }

    fn record_exit(&self, exit: PipeExit) {
        let Some(ref metrics) = self.metrics else {
            return;
        };
        let slot = match self.stream {
            PipeStream::Stdout => &metrics.stdout_exit,
            PipeStream::Stderr => &metrics.stderr_exit,
        };
        *slot.lock().unwrap_or_else(|poison| poison.into_inner()) = Some(exit);
    }
}

#[cfg(test)]
impl Drop for ActiveReaderGuard {
    fn drop(&mut self) {
        if let Some(ref metrics) = self.metrics {
            metrics.active.fetch_sub(1, Ordering::SeqCst);
        }
    }
}

pub(super) struct PipeReaderHandle {
    rx: mpsc::Receiver<std::io::Result<String>>,
    cancel: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl PipeReaderHandle {
    fn stop_and_join(&mut self) {
        self.cancel.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }

    fn cancel_and_finish(mut self) -> Option<std::io::Result<String>> {
        self.stop_and_join();
        self.rx.try_recv().ok()
    }
}

impl Drop for PipeReaderHandle {
    fn drop(&mut self) {
        self.stop_and_join();
    }
}

enum PipePoll {
    /// Positive byte budget to read, or `0` when the peer closed the pipe.
    Ready(usize),
    Wait,
}

fn spawn_pipe_worker<F>(stream: PipeStream, work: F) -> PipeReaderHandle
where
    F: FnOnce(&AtomicBool) -> (std::io::Result<String>, PipeExit) + Send + 'static,
{
    let (tx, rx) = mpsc::sync_channel(1);
    let cancel = Arc::new(AtomicBool::new(false));
    let reader_cancel = Arc::clone(&cancel);
    #[cfg(test)]
    let guard = ActiveReaderGuard::capture(stream);
    #[cfg(not(test))]
    let _ = stream;
    let thread = std::thread::spawn(move || {
        #[cfg(test)]
        let guard = guard;
        let (result, exit_reason) = work(&reader_cancel);
        #[cfg(test)]
        guard.record_exit(exit_reason);
        #[cfg(not(test))]
        let _ = exit_reason;
        let _ = tx.send(result);
    });
    PipeReaderHandle {
        rx,
        cancel,
        thread: Some(thread),
    }
}

fn read_non_interrupted<R: Read>(reader: &mut R, buf: &mut [u8]) -> std::io::Result<Option<usize>> {
    match reader.read(buf) {
        Ok(n) => Ok(Some(n)),
        Err(err) if err.kind() == std::io::ErrorKind::Interrupted => Ok(None),
        Err(err) => Err(err),
    }
}

fn read_pipe_loop<R: Read, Poll: FnMut() -> std::io::Result<PipePoll>>(
    mut reader: R,
    cancel: &AtomicBool,
    mut poll_ready: Poll,
) -> (std::io::Result<String>, PipeExit) {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    while !cancel.load(Ordering::Acquire) {
        let max_bytes = match poll_ready() {
            Ok(PipePoll::Wait) => continue,
            Ok(PipePoll::Ready(0)) => {
                return (
                    Ok(String::from_utf8_lossy(&buf).into_owned()),
                    PipeExit::Eof,
                );
            }
            Ok(PipePoll::Ready(limit)) => limit.min(chunk.len()),
            Err(err) => return (Err(err), PipeExit::Error),
        };
        match read_non_interrupted(&mut reader, &mut chunk[..max_bytes]) {
            Ok(Some(0)) => {
                return (
                    Ok(String::from_utf8_lossy(&buf).into_owned()),
                    PipeExit::Eof,
                );
            }
            Ok(Some(n)) => buf.extend_from_slice(&chunk[..n]),
            Ok(None) => {}
            Err(err) => return (Err(err), PipeExit::Error),
        }
    }
    (
        Ok(String::from_utf8_lossy(&buf).into_owned()),
        PipeExit::Cancelled,
    )
}

#[cfg(unix)]
pub(super) fn spawn_pipe_reader<R: Read + std::os::unix::io::AsRawFd + Send + 'static>(
    stream: PipeStream,
    reader: R,
) -> PipeReaderHandle {
    spawn_pipe_worker(stream, move |cancel| {
        let fd = reader.as_raw_fd();
        read_pipe_loop(reader, cancel, || poll_unix_fd(fd))
    })
}

#[cfg(unix)]
fn poll_unix_fd(fd: libc::c_int) -> std::io::Result<PipePoll> {
    let mut pfd = libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: `pfd` points to one valid `pollfd` struct for the duration of `poll`.
    let rc = unsafe { libc::poll(&mut pfd, 1, PIPE_POLL_SLICE_MS) };
    if rc == 0 {
        return Ok(PipePoll::Wait);
    }
    if rc < 0 {
        let err = std::io::Error::last_os_error();
        return if err.kind() == std::io::ErrorKind::Interrupted {
            Ok(PipePoll::Wait)
        } else {
            Err(err)
        };
    }
    if pfd.revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR) != 0 {
        Ok(PipePoll::Ready(4096))
    } else {
        Ok(PipePoll::Wait)
    }
}

#[cfg(windows)]
pub(super) fn spawn_pipe_reader<R: Read + std::os::windows::io::AsRawHandle + Send + 'static>(
    stream: PipeStream,
    reader: R,
) -> PipeReaderHandle {
    spawn_pipe_worker(stream, move |cancel| {
        let handle = reader.as_raw_handle();
        read_pipe_loop(reader, cancel, || poll_windows_pipe(handle))
    })
}

#[cfg(windows)]
fn poll_windows_pipe(handle: std::os::windows::io::RawHandle) -> std::io::Result<PipePoll> {
    use windows::Win32::Foundation::{ERROR_BROKEN_PIPE, HANDLE};
    use windows::Win32::System::Pipes::PeekNamedPipe;

    let mut available: u32 = 0;
    // SAFETY: `handle` is an open pipe read handle owned by the caller for the call duration.
    let result =
        unsafe { PeekNamedPipe(HANDLE(handle), None, 0, None, Some(&mut available), None) };
    match result {
        Ok(()) if available > 0 => Ok(PipePoll::Ready(available as usize)),
        Ok(()) => {
            std::thread::sleep(WINDOWS_PIPE_POLL_SLICE);
            Ok(PipePoll::Wait)
        }
        Err(err) if err.code() == ERROR_BROKEN_PIPE.to_hresult() => Ok(PipePoll::Ready(0)),
        Err(err) => Err(std::io::Error::other(err)),
    }
}

pub(super) fn drain_pipe_best_effort(handle: Option<PipeReaderHandle>, budget: Duration) -> String {
    let Some(handle) = handle else {
        return String::new();
    };
    match handle.rx.recv_timeout(budget) {
        Ok(outcome) => outcome.unwrap_or_default(),
        Err(_) => handle
            .cancel_and_finish()
            .and_then(Result::ok)
            .unwrap_or_default(),
    }
}

pub(super) fn drain_pipe_checked(
    handle: Option<PipeReaderHandle>,
    budget: Duration,
    program: &str,
    stream: &str,
) -> Result<String, OsProxyError> {
    let Some(handle) = handle else {
        return Ok(String::new());
    };
    match handle.rx.recv_timeout(budget) {
        Ok(Ok(text)) => Ok(text),
        Ok(Err(error)) => Err(OsProxyError::command(
            program,
            CommandFailureKind::Spawn,
            format!("failed to read {stream} from {program}: {error}"),
            String::new(),
        )),
        Err(mpsc::RecvTimeoutError::Timeout) => {
            let _ = handle.cancel_and_finish();
            Err(OsProxyError::command(
                program,
                CommandFailureKind::Timeout,
                format!("{program} {stream} remained open after process exit"),
                String::new(),
            ))
        }
        Err(mpsc::RecvTimeoutError::Disconnected) => Err(OsProxyError::command(
            program,
            CommandFailureKind::Spawn,
            format!("{stream} reader for {program} terminated unexpectedly"),
            String::new(),
        )),
    }
}
