use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tempfile::NamedTempFile;

use crate::OsProxyError;

use super::keys::Key;

const JOURNAL_VERSION: u8 = 1;
const JOURNAL_FILE: &str = "gnome-proxy-snapshot.json";
const LOCK_FILE: &str = "gnome-proxy-session.lock";

#[derive(Deserialize, Serialize)]
pub(super) struct Change {
    pub(super) key: Key,
    pub(super) before: Option<String>,
    pub(super) applied: String,
}

#[derive(Deserialize, Serialize)]
struct Journal {
    version: u8,
    changes: Vec<Change>,
}

pub(super) struct SessionStore {
    dir: PathBuf,
    _lock: File,
}

impl SessionStore {
    pub(super) fn open(dir: &Path) -> Result<Self, OsProxyError> {
        DirBuilder::new()
            .mode(0o700)
            .recursive(true)
            .create(dir)
            .map_err(write_error)?;
        let lock = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .mode(0o600)
            .open(dir.join(LOCK_FILE))
            .map_err(write_error)?;
        lock.try_lock().map_err(|error| {
            OsProxyError::OperationFailed(format!("cannot acquire GNOME proxy session: {error}"))
        })?;
        Ok(Self {
            dir: dir.into(),
            _lock: lock,
        })
    }

    pub(super) fn load(&self) -> Result<Option<Vec<Change>>, OsProxyError> {
        let bytes = match fs::read(self.dir.join(JOURNAL_FILE)) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => {
                return Err(OsProxyError::ReadFailed(format!(
                    "GNOME proxy snapshot: {error}"
                )))
            }
        };
        let invalid = || OsProxyError::RestoreFailed("invalid GNOME proxy snapshot".into());
        let journal: Journal = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
        if journal.version != JOURNAL_VERSION
            || !Key::ALL
                .into_iter()
                .eq(journal.changes.iter().map(|change| change.key))
        {
            return Err(invalid());
        }
        Ok(Some(journal.changes))
    }

    pub(super) fn save(&self, changes: Vec<Change>) -> Result<(), OsProxyError> {
        let bytes = serde_json::to_vec(&Journal {
            version: JOURNAL_VERSION,
            changes,
        })
        .map_err(|error| {
            OsProxyError::OperationFailed(format!("encode GNOME proxy snapshot: {error}"))
        })?;
        let mut temp = NamedTempFile::new_in(&self.dir).map_err(write_error)?;
        temp.write_all(&bytes).map_err(write_error)?;
        temp.as_file().sync_all().map_err(write_error)?;
        temp.persist_noclobber(self.dir.join(JOURNAL_FILE))
            .map_err(|error| write_error(error.error))?;
        File::open(&self.dir)
            .and_then(|dir| dir.sync_all())
            .map_err(write_error)
    }

    pub(super) fn clear(&self) -> Result<(), OsProxyError> {
        fs::remove_file(self.dir.join(JOURNAL_FILE))
            .and_then(|()| File::open(&self.dir)?.sync_all())
            .map_err(|error| {
                OsProxyError::SnapshotForgetFailed(format!("GNOME proxy snapshot: {error}"))
            })
    }
}

fn write_error(error: io::Error) -> OsProxyError {
    OsProxyError::OperationFailed(format!("persist GNOME proxy snapshot: {error}"))
}
