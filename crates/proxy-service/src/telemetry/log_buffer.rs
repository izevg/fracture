//! In-memory ring buffer for service logs and optional Xray error-log tailing.

use std::collections::VecDeque;
use std::fmt::{self, Write as _};
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use chrono::Utc;
use proxy_core::telemetry::logs::LogTailRequest;
use proxy_core::{
    infer_log_level, redact_log_message, LogEvent, LogLevel, LogSource, LogTailResponse,
};
use tracing::field::{Field, Visit};
use tracing::{Event, Level, Subscriber};
use tracing_subscriber::layer::{Context, Layer};
use tracing_subscriber::prelude::*;
use tracing_subscriber::{EnvFilter, Registry};

const MAX_BUFFER_EVENTS: usize = 2000;
const MAX_INGEST_BYTES: u64 = 64 * 1024;

static GLOBAL_BUFFER: OnceLock<LogBuffer> = OnceLock::new();

/// Thread-safe ring buffer of sanitized log events.
pub struct LogBuffer {
    inner: Mutex<LogBufferInner>,
    /// Serializes on-disk Xray log tailing without holding `inner` across file I/O.
    xray_io_lock: Mutex<()>,
}

struct LogBufferInner {
    events: VecDeque<LogEvent>,
    next_id: u64,
    /// Byte offset for incremental ingestion of the on-disk Xray error log.
    xray_file_byte_offset: u64,
}

impl LogBuffer {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(LogBufferInner {
                events: VecDeque::with_capacity(MAX_BUFFER_EVENTS),
                next_id: 1,
                xray_file_byte_offset: 0,
            }),
            xray_io_lock: Mutex::new(()),
        }
    }

    pub fn append(&self, level: LogLevel, source: LogSource, raw_message: &str) -> u64 {
        let message = redact_log_message(raw_message);
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let id = guard.next_id;
        guard.next_id = guard.next_id.saturating_add(1);

        let event = LogEvent {
            id,
            timestamp_ms: Utc::now().timestamp_millis(),
            level,
            source,
            message,
        };

        if guard.events.len() >= MAX_BUFFER_EVENTS {
            guard.events.pop_front();
        }
        guard.events.push_back(event);
        id
    }

    pub fn tail(&self, request: LogTailRequest) -> LogTailResponse {
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let limit = request.limit.clamp(1, 500) as usize;
        let requested_after = request.after_id.unwrap_or(0);
        // If the daemon restarted and IDs reset below the client's cursor, recover from 0.
        let latest_id = guard.events.back().map_or(0, |event| event.id);
        let after_id = if requested_after > latest_id {
            0
        } else {
            requested_after
        };

        let filtered: Vec<LogEvent> = guard
            .events
            .iter()
            .filter(|event| event.id > after_id)
            .filter(|event| matches_source(event, request.sources.as_deref()))
            .filter(|event| matches_level(event, request.levels.as_deref()))
            .cloned()
            .collect();

        let start = filtered.len().saturating_sub(limit);
        let events: Vec<LogEvent> = filtered[start..].to_vec();
        let next_cursor = events.last().map(|event| event.id);

        LogTailResponse {
            events,
            next_cursor,
        }
    }

    /// Appends new lines from the on-disk Xray error log into the ring buffer.
    ///
    /// Performs all file I/O outside `self.inner` so async tracing callers never block on disk I/O.
    pub fn ingest_xray_file(&self, path: &Path) {
        let _io_guard = self.xray_io_lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut file = match fs::File::open(path) {
            Ok(file) => file,
            Err(_) => return,
        };

        let file_len = match file.metadata() {
            Ok(metadata) => metadata.len(),
            Err(_) => return,
        };

        let start_offset = {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if file_len < guard.xray_file_byte_offset {
                guard.xray_file_byte_offset = 0;
            }
            if guard.xray_file_byte_offset >= file_len {
                return;
            }
            guard.xray_file_byte_offset
        };

        if file.seek(SeekFrom::Start(start_offset)).is_err() {
            return;
        }

        let unread = file_len.saturating_sub(start_offset);
        let read_cap = unread.min(MAX_INGEST_BYTES);
        let mut reader = file.take(read_cap);
        let mut chunk = Vec::new();
        if reader.read_to_end(&mut chunk).is_err() || chunk.is_empty() {
            return;
        }

        // Consume up to the last newline; if a single line exceeds MAX_INGEST_BYTES without '\n',
        // consume the whole chunk so ingestion never wedges permanently.
        let consumed = match chunk.iter().rposition(|byte| *byte == b'\n') {
            Some(index) => index + 1,
            None if (chunk.len() as u64) >= MAX_INGEST_BYTES => chunk.len(),
            None => return,
        };
        let chunk_str = String::from_utf8_lossy(&chunk[..consumed]);
        let parsed: Vec<(LogLevel, String)> = chunk_str
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| (infer_log_level(line), redact_log_message(line)))
            .collect();

        let now_ms = Utc::now().timestamp_millis();
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        for (level, message) in parsed {
            let id = guard.next_id;
            guard.next_id = guard.next_id.saturating_add(1);
            let event = LogEvent {
                id,
                timestamp_ms: now_ms,
                level,
                source: LogSource::Xray,
                message,
            };
            if guard.events.len() >= MAX_BUFFER_EVENTS {
                guard.events.pop_front();
            }
            guard.events.push_back(event);
        }
        guard.xray_file_byte_offset = start_offset.saturating_add(consumed as u64);
    }

    /// Resets the tracked byte offset for Xray error log ingestion (call only after truncating/rotating the file).
    #[allow(dead_code)]
    pub fn reset_xray_file_offset(&self) {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.xray_file_byte_offset = 0;
    }
}

impl Default for LogBuffer {
    fn default() -> Self {
        Self::new()
    }
}

/// Initializes the process-global log buffer. Must run before tracing subscriber setup.
pub fn init_global() {
    let _ = GLOBAL_BUFFER.set(LogBuffer::new());
}

/// File ingest on the blocking pool so the actor/IPC loop never holds the mutex over IO.
pub async fn ingest_xray_file_async(path: PathBuf) {
    let _ = tokio::task::spawn_blocking(move || {
        global().ingest_xray_file(&path);
    })
    .await;
}

/// Returns the process-global log buffer.
pub fn global() -> &'static LogBuffer {
    GLOBAL_BUFFER.get_or_init(LogBuffer::new)
}

/// Installs fmt + env-filter + service log capture layers.
pub fn init_tracing_subscriber() {
    init_global();

    let env_filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));

    Registry::default()
        .with(env_filter)
        .with(tracing_subscriber::fmt::layer())
        .with(ServiceLogLayer)
        .init();
}

struct ServiceLogLayer;

impl<S> Layer<S> for ServiceLogLayer
where
    S: Subscriber,
{
    fn on_event(&self, event: &Event<'_>, _ctx: Context<'_, S>) {
        let level = match *event.metadata().level() {
            Level::ERROR => LogLevel::Error,
            Level::WARN => LogLevel::Warn,
            Level::INFO => LogLevel::Info,
            Level::DEBUG | Level::TRACE => LogLevel::Debug,
        };

        let mut visitor = MessageVisitor::default();
        event.record(&mut visitor);
        if visitor.message.is_empty() {
            return;
        }

        global().append(level, LogSource::Service, &visitor.message);
    }
}

#[derive(Default)]
struct MessageVisitor {
    message: String,
}

impl Visit for MessageVisitor {
    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        if field.name() == "message" {
            self.message = format!("{value:?}");
            if self.message.starts_with('"')
                && self.message.ends_with('"')
                && self.message.len() >= 2
            {
                self.message = self.message[1..self.message.len() - 1].to_string();
            }
        } else if self.message.is_empty() {
            let _ = write!(self.message, "{}={value:?}", field.name());
        } else {
            let _ = write!(self.message, " {}={value:?}", field.name());
        }
    }

    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "message" {
            self.message = value.to_string();
        } else if self.message.is_empty() {
            self.message = format!("{}={value}", field.name());
        } else {
            let _ = write!(self.message, " {}={value}", field.name());
        }
    }
}

fn matches_source(event: &LogEvent, sources: Option<&[LogSource]>) -> bool {
    match sources {
        Some(list) if !list.is_empty() => list.contains(&event.source),
        _ => true,
    }
}

fn matches_level(event: &LogEvent, levels: Option<&[LogLevel]>) -> bool {
    match levels {
        Some(list) if !list.is_empty() => list.contains(&event.level),
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;

    #[test]
    fn append_and_tail_respects_limit_and_cursor() {
        let buffer = LogBuffer::new();
        for index in 0..5 {
            buffer.append(LogLevel::Info, LogSource::Service, &format!("line {index}"));
        }

        let first = buffer.tail(LogTailRequest {
            after_id: None,
            limit: 2,
            sources: None,
            levels: None,
        });
        assert_eq!(first.events.len(), 2);
        assert_eq!(first.events[0].message, "line 3");
        assert_eq!(first.next_cursor, Some(5));

        let second = buffer.tail(LogTailRequest {
            after_id: Some(4),
            limit: 10,
            sources: None,
            levels: None,
        });
        assert_eq!(second.events.len(), 1);
        assert_eq!(second.events[0].message, "line 4");
    }

    #[test]
    fn append_redacts_secrets() {
        let buffer = LogBuffer::new();
        buffer.append(
            LogLevel::Error,
            LogSource::Service,
            "failed vless://11111111-1111-1111-1111-111111111111@host.example:443",
        );

        let response = buffer.tail(LogTailRequest::default());
        assert_eq!(response.events.len(), 1);
        assert!(!response.events[0]
            .message
            .contains("11111111-1111-1111-1111-111111111111"));
    }

    #[test]
    fn ingest_xray_file_appends_with_monotonic_ids() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("xray-error.log");
        let mut file = fs::File::create(&path).unwrap();
        writeln!(file, "[Info] first").unwrap();
        writeln!(file, "[Warning] second").unwrap();

        let buffer = LogBuffer::new();
        buffer.append(LogLevel::Info, LogSource::Service, "service line");
        buffer.ingest_xray_file(&path);

        let response = buffer.tail(LogTailRequest {
            after_id: None,
            limit: 10,
            sources: None,
            levels: None,
        });
        assert_eq!(response.events.len(), 3);
        assert_eq!(response.events[0].source, LogSource::Service);
        assert_eq!(response.events[1].source, LogSource::Xray);
        assert_eq!(response.events[1].level, LogLevel::Info);
        assert_eq!(response.events[2].level, LogLevel::Warn);
        assert!(response.events[1].id < response.events[2].id);

        writeln!(file, "[Error] third").unwrap();
        buffer.ingest_xray_file(&path);

        let incremental = buffer.tail(LogTailRequest {
            after_id: response.next_cursor,
            limit: 10,
            sources: None,
            levels: None,
        });
        assert_eq!(incremental.events.len(), 1);
        assert!(incremental.events[0].message.contains("[Error]"));
        assert!(incremental.events[0].id > response.next_cursor.unwrap());
    }

    #[test]
    fn ingest_xray_file_reads_large_log_incrementally() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("xray-error.log");
        let mut file = fs::File::create(&path).unwrap();
        for index in 0..800 {
            writeln!(
                file,
                "[Info] line-{index:04} 1234567890abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ__payload__"
            )
            .unwrap();
        }

        let buffer = LogBuffer::new();
        buffer.ingest_xray_file(&path);
        let first = buffer.tail(LogTailRequest {
            after_id: None,
            limit: 2000,
            sources: Some(vec![LogSource::Xray]),
            levels: None,
        });

        let first_cursor = first.next_cursor;
        buffer.ingest_xray_file(&path);
        let second = buffer.tail(LogTailRequest {
            after_id: first_cursor,
            limit: 2000,
            sources: Some(vec![LogSource::Xray]),
            levels: None,
        });

        assert!(!first.events.is_empty());
        assert!(!second.events.is_empty());
        assert!(second
            .events
            .iter()
            .any(|event| event.message.contains("line-0799")));
    }

    #[test]
    fn tail_recovers_when_client_cursor_exceeds_restarted_buffer_id() {
        let buffer = LogBuffer::new();
        buffer.append(LogLevel::Info, LogSource::Service, "after restart");

        let response = buffer.tail(LogTailRequest {
            after_id: Some(450),
            limit: 20,
            sources: None,
            levels: None,
        });
        assert_eq!(response.events.len(), 1);
        assert_eq!(response.events[0].id, 1);
        assert_eq!(response.next_cursor, Some(1));
    }

    #[test]
    fn ingest_xray_file_does_not_wedge_on_overlong_line_without_newline() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("xray-error.log");
        let overlong = "A".repeat((MAX_INGEST_BYTES as usize) + 128);
        fs::write(&path, format!("{overlong}\n[Warn] after-long\n")).unwrap();

        let buffer = LogBuffer::new();
        buffer.ingest_xray_file(&path);
        buffer.ingest_xray_file(&path);

        let all = buffer.tail(LogTailRequest {
            after_id: None,
            limit: 50,
            sources: Some(vec![LogSource::Xray]),
            levels: None,
        });
        assert!(all.events.iter().any(|e| e.message.contains("after-long")));
    }
}
