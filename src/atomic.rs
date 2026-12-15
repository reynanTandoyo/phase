//! Atomic file writes via sibling temp file, fsync, and atomic replace.
//!
//! Ensures state and journal files are never observed half-written even under
//! concurrent readers or abrupt process termination (DEC-003).

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::error::PhaseError;

static TMP_COUNTER: AtomicU64 = AtomicU64::new(1);

/// Atomically writes `bytes` to `path` by writing to a sibling temporary file,
/// flushing to disk with `sync_all`, and replacing `path`.
pub fn write_atomic(path: impl AsRef<Path>, bytes: &[u8]) -> Result<(), PhaseError> {
    let target = path.as_ref();
    let parent = match target.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    fs::create_dir_all(parent)?;

    let (mut file, tmp_path) = create_sibling_temp(parent, target)?;

    let write_result = (|| -> io::Result<()> {
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(())
    })();

    // Close the handle before replacing (required on Windows).
    drop(file);

    if let Err(err) = write_result {
        let _ = fs::remove_file(&tmp_path);
        return Err(err.into());
    }

    if let Err(err) = replace_file(&tmp_path, target, parent) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err.into());
    }

    Ok(())
}

/// Convenience wrapper around [`write_atomic`] for UTF-8 string content.
pub fn write_atomic_str(path: impl AsRef<Path>, content: &str) -> Result<(), PhaseError> {
    write_atomic(path, content.as_bytes())
}

fn create_sibling_temp(parent: &Path, target: &Path) -> io::Result<(File, PathBuf)> {
    let stem = target
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("file");
    let pid = std::process::id();

    for _ in 0..64 {
        let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let tmp_name = format!(".{stem}.tmp.{pid}.{seq}");
        let tmp_path = parent.join(tmp_name);

        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)
        {
            Ok(file) => return Ok((file, tmp_path)),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err),
        }
    }

    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        format!(
            "failed to allocate unique temp file beside '{}'",
            target.display()
        ),
    ))
}

#[cfg(windows)]
fn replace_file(tmp_path: &Path, target: &Path, _parent: &Path) -> io::Result<()> {
    use std::iter::once;
    use std::os::windows::ffi::OsStrExt;
    use std::thread;
    use std::time::Duration;
    use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION};
    use windows_sys::Win32::Storage::FileSystem::{
        MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
    };

    let src: Vec<u16> = tmp_path.as_os_str().encode_wide().chain(once(0)).collect();
    let dst: Vec<u16> = target.as_os_str().encode_wide().chain(once(0)).collect();

    const MAX_ATTEMPTS: usize = 6;
    for attempt in 0..MAX_ATTEMPTS {
        // SAFETY: `src` and `dst` are valid null-terminated UTF-16 strings.
        let ok = unsafe {
            MoveFileExW(
                src.as_ptr(),
                dst.as_ptr(),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        };
        if ok != 0 {
            return Ok(());
        }

        let err = io::Error::last_os_error();
        let transient = matches!(
            err.raw_os_error(),
            Some(code)
                if code == ERROR_ACCESS_DENIED as i32
                    || code == ERROR_SHARING_VIOLATION as i32
        );
        if transient && attempt + 1 < MAX_ATTEMPTS {
            thread::sleep(Duration::from_millis(5 * (attempt as u64 + 1)));
            continue;
        }
        return Err(err);
    }

    Err(io::Error::last_os_error())
}

#[cfg(unix)]
fn replace_file(tmp_path: &Path, target: &Path, parent: &Path) -> io::Result<()> {
    fs::rename(tmp_path, target)?;
    if let Ok(dir) = File::open(parent) {
        let _ = dir.sync_all();
    }
    Ok(())
}
