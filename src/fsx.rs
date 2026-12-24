//! Small file helpers for data that must not be half written or readable by other users.

use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Write `bytes` to `path` so that it is either the old or the new file, never half of one, and
/// (on Unix) readable only by this user. The folder is created (private, too) if needed.
pub fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    write_atomic(path, bytes, true)
}

/// As `write_private`, without waiting for the disk: for caches, where losing the newest file in a
/// power cut costs only a download.
pub fn write_cache(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    write_atomic(path, bytes, false)
}

/// As `write_private`, but never over a file that is there already.
pub fn write_new(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = write_beside(path, bytes, true)?;
    let result = put_new(&tmp, path, |tmp, path| std::fs::hard_link(tmp, path));
    let _ = std::fs::remove_file(&tmp);
    result
}

fn put_new(tmp: &Path, path: &Path, link: impl Fn(&Path, &Path) -> std::io::Result<()>) -> std::io::Result<()> {
    match link(tmp, path) {
        Err(error) if error.kind() != std::io::ErrorKind::AlreadyExists => {
            // Not every file system has hard links. Renaming replaces what is there, so the name is taken first;
            // an app that ends between the two leaves an empty file.
            std::fs::File::create_new(path)?;
            std::fs::rename(tmp, path).inspect_err(|_| drop(std::fs::remove_file(path)))
        }
        result => result,
    }
}

/// Read a file of at most `max` bytes; a bigger one is not ours to read.
pub fn read_limited(path: &Path, max: u64) -> std::io::Result<Vec<u8>> {
    use std::io::Read;
    let file = std::fs::File::open(path)?;
    if file.metadata()?.len() > max {
        return Err(std::io::Error::other("file too large"));
    }
    let mut bytes = Vec::new();
    file.take(max + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max {
        return Err(std::io::Error::other("file too large"));
    }
    Ok(bytes)
}

fn write_atomic(path: &Path, bytes: &[u8], sync: bool) -> std::io::Result<()> {
    let tmp = write_beside(path, bytes, sync)?;
    let result = std::fs::rename(&tmp, path);
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// The whole file under a temporary name in the folder of `path`, or nothing.
fn write_beside(path: &Path, bytes: &[u8], sync: bool) -> std::io::Result<std::path::PathBuf> {
    let dir = path.parent().ok_or_else(|| std::io::Error::other("no folder"))?;
    create_private_dir(dir)?;
    let name = path.file_name().ok_or_else(|| std::io::Error::other("no file name"))?;
    let mut tmp_name = std::ffi::OsString::from(".");
    tmp_name.push(name);
    // two threads can write the same file
    static WRITES: AtomicUsize = AtomicUsize::new(0);
    tmp_name.push(format!(".{}.{}.tmp", std::process::id(), WRITES.fetch_add(1, Ordering::Relaxed)));
    let tmp = dir.join(tmp_name);
    let result: std::io::Result<()> = (|| {
        let mut file = temporary_file(&tmp)?;
        file.write_all(bytes)?;
        if sync {
            file.sync_all()?;
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result.map(|()| tmp)
}

/// Always a new file: one that was left behind can be a second name of a finished file.
fn temporary_file(tmp: &Path) -> std::io::Result<std::fs::File> {
    let _ = std::fs::remove_file(tmp);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(tmp)
}

/// Create a folder (and its parents); the folder itself is private to this user on Unix.
pub fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    if dir.is_dir() {
        return Ok(());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)
    }
    #[cfg(not(unix))]
    {
        std::fs::create_dir_all(dir)
    }
}

/// A folder for sockets and scratch files that only this user can enter: `$XDG_RUNTIME_DIR`
/// where there is one (it is private by definition), otherwise a folder of our own in the
/// user's cache (never the shared temp folder, where another user could plant files).
#[cfg(unix)]
pub fn runtime_dir() -> std::path::PathBuf {
    if let Some(dir) = dirs::runtime_dir() {
        return dir;
    }
    let dir = dirs::cache_dir().unwrap_or_else(std::env::temp_dir).join("oxytide").join("run");
    let _ = create_private_dir(&dir);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
    }
    dir
}

/// Hand memory the allocator keeps but no longer uses back to the system: after the window closed,
/// a lot of it is free at once.
pub fn trim_heap() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        unsafe extern "C" {
            fn malloc_trim(pad: usize) -> i32;
        }
        // SAFETY: glibc's malloc_trim only walks the allocator's own free lists; it takes its locks
        // itself and is safe to call from any thread at any time.
        unsafe {
            malloc_trim(0);
        }
    }
}

/// Keep a cache folder under `limit` bytes: once it is over, delete the files written longest ago
/// until it is down to three quarters. Folders inside it are left alone.
pub fn prune_dir(dir: &Path, limit: u64) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut files: Vec<_> = entries
        .filter_map(Result::ok)
        .filter_map(|e| {
            let meta = e.metadata().ok().filter(std::fs::Metadata::is_file)?;
            Some((e.path(), meta.len(), meta.modified().ok()?))
        })
        .collect();
    let mut total: u64 = files.iter().map(|f| f.1).sum();
    if total <= limit {
        return;
    }
    files.sort_by_key(|f| f.2);
    for (path, size, _) in files {
        if total <= limit / 4 * 3 {
            break;
        }
        if std::fs::remove_file(path).is_ok() {
            total = total.saturating_sub(size);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_file_never_replaces_another() {
        let dir = std::env::temp_dir().join(format!("oxytide-new-{}", std::process::id()));
        let path = dir.join("theme.toml");
        write_new(&path, b"first").unwrap();
        assert_eq!(write_new(&path, b"second").unwrap_err().kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read(&path).unwrap(), b"first");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "nothing is left beside it");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_new_file_is_whole_as_soon_as_it_has_its_name() {
        let dir = std::env::temp_dir().join(format!("oxytide-put-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let [tmp, path] = ["tmp", "theme.toml"].map(|name| dir.join(name));
        std::fs::write(&tmp, "whole").unwrap();
        let is_linked = std::cell::Cell::new(false);
        put_new(&tmp, &path, |tmp, path| {
            assert!(!path.exists());
            is_linked.set(true);
            std::fs::hard_link(tmp, path)
        })
        .unwrap();
        assert!(is_linked.get() && std::fs::read(&path).unwrap() == b"whole");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_leftover_of_a_copy_is_no_way_into_a_theme() {
        let dir = std::env::temp_dir().join(format!("oxytide-leftover-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let [tmp, mine] = ["tmp", "mine.toml"].map(|name| dir.join(name));
        std::fs::write(&mine, "my work").unwrap();
        std::fs::hard_link(&mine, &tmp).unwrap();
        temporary_file(&tmp).unwrap().write_all(b"second").unwrap();
        assert_eq!(std::fs::read(&mine).unwrap(), b"my work");
        assert_eq!(std::fs::read(&tmp).unwrap(), b"second");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn writes_at_the_same_time_do_not_meet() {
        let dir = std::env::temp_dir().join(format!("oxytide-same-time-{}", std::process::id()));
        let path = dir.join("settings.json");
        std::thread::scope(|scope| {
            for letter in *b"abcd" {
                let path = &path;
                scope.spawn(move || {
                    for _ in 0..100 {
                        write_cache(path, &[letter; 100_000]).unwrap();
                        let read = std::fs::read(path).unwrap();
                        assert!(read.len() == 100_000 && read.iter().all(|other| *other == read[0]));
                    }
                });
            }
        });
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_new_file_needs_no_hard_links() {
        let dir = std::env::temp_dir().join(format!("oxytide-no-links-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let [tmp, path] = ["tmp", "theme.toml"].map(|name| dir.join(name));
        for kind in [std::io::ErrorKind::Unsupported, std::io::ErrorKind::PermissionDenied] {
            let put = |text: &str| {
                std::fs::write(&tmp, text).unwrap();
                put_new(&tmp, &path, |_, _| Err(kind.into()))
            };
            put("first").unwrap();
            assert_eq!(put("second").unwrap_err().kind(), std::io::ErrorKind::AlreadyExists);
            assert_eq!(std::fs::read(&path).unwrap(), b"first");
            std::fs::remove_file(&path).unwrap();
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn writes_whole_and_private_files() {
        let dir = std::env::temp_dir().join(format!("oxytide-fsx-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("sub").join("secret.json");
        write_private(&path, b"one").unwrap();
        write_private(&path, b"two").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"two");
        let leftovers: Vec<_> = std::fs::read_dir(path.parent().unwrap()).unwrap().flatten().collect();
        assert_eq!(leftovers.len(), 1, "no temp file stays behind");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
            assert_eq!(std::fs::metadata(path.parent().unwrap()).unwrap().permissions().mode() & 0o777, 0o700);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
