//! Atomic file write helpers shared across Soulshale plugins.
//!
//! Uses a unique temp file in the target directory (PID + monotonic counter) so concurrent
//! writers targeting the same path never clobber each other's temporary files.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Atomically writes `bytes` to `path` by writing to a unique sibling temp file,
/// flushing + syncing it, and renaming it into place.
///
/// Creates parent directories if needed. Removes the temporary file on failure.
pub fn write_atomic_unique(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }

    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("file");
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let tmp: PathBuf = path.with_file_name(format!(".{file_name}.{pid}.{seq}.tmp"));

    let write_res = (|| -> io::Result<()> {
        let mut f = File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        Ok(())
    })();

    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }

    match fs::rename(&tmp, path) {
        Ok(()) => Ok(()),
        #[cfg(windows)]
        Err(_) if path.exists() => {
            // Windows `std::fs::rename` does not always overwrite an existing file atomically
            // when another handle was briefly open; remove + rename is the pure-std fallback.
            fs::remove_file(path)
                .and_then(|()| fs::rename(&tmp, path))
                .inspect_err(|_| {
                    let _ = fs::remove_file(&tmp);
                })
        }
        Err(err) => {
            let _ = fs::remove_file(&tmp);
            Err(err)
        }
    }
}

/// Convenience wrapper for UTF-8 strings.
pub fn write_atomic_str(path: &Path, content: &str) -> io::Result<()> {
    write_atomic_unique(path, content.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_atomic_unique_creates_and_replaces_without_leftover_tmp() {
        let dir = std::env::temp_dir().join(format!("abi_support_atomic_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let target = dir.join("nested").join("data.yml");

        write_atomic_str(&target, "first: 1\n").unwrap();
        assert_eq!(fs::read_to_string(&target).unwrap(), "first: 1\n");

        write_atomic_str(&target, "second: 2\n").unwrap();
        assert_eq!(fs::read_to_string(&target).unwrap(), "second: 2\n");

        let leftovers: Vec<_> = fs::read_dir(target.parent().unwrap())
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "leftover tmp files: {leftovers:?}");
        let _ = fs::remove_dir_all(&dir);
    }
}
