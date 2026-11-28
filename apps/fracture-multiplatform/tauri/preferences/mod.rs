use std::io::ErrorKind;
use std::path::Path;

use tokio::fs;

pub(crate) async fn write_flag(path: &Path, enabled: bool) -> std::io::Result<()> {
    if enabled {
        if let Some(directory) = path.parent() {
            fs::create_dir_all(directory).await?;
        }
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .await
        {
            Ok(_) => Ok(()),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => Ok(()),
            Err(error) => Err(error),
        }
    } else {
        match fs::remove_file(path).await {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        }
    }
}
