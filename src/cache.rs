//! Small on-disk JSON cache so lists and covers show up instantly on start.

use std::path::PathBuf;

use serde::{de::DeserializeOwned, Serialize};

/// `None` in tests, which must neither read nor clear the cache of whoever runs them, unless a test
/// has set a folder of its own for its thread.
pub fn dir() -> Option<PathBuf> {
    #[cfg(test)]
    return TEST_DIR.with_borrow(Clone::clone);
    #[cfg(not(test))]
    dirs::cache_dir().map(|d| d.join("oxytide").join("data"))
}

#[cfg(test)]
thread_local! {
    static TEST_DIR: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

/// The cache of this thread's test, until it is dropped.
#[cfg(test)]
pub struct TestDir(PathBuf);

/// For a thread that works for a test.
#[cfg(test)]
pub fn use_dir(dir: Option<PathBuf>) {
    TEST_DIR.set(dir);
}

#[cfg(test)]
pub fn test_dir() -> TestDir {
    static MADE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = MADE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!("oxytide-cache-{}-{n}", std::process::id()));
    TEST_DIR.set(Some(path.clone()));
    TestDir(path)
}

#[cfg(test)]
impl Drop for TestDir {
    fn drop(&mut self) {
        TEST_DIR.set(None);
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn file(name: &str) -> Option<PathBuf> {
    let safe: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' })
        .collect();
    dir().map(|d| d.join(format!("{safe}.json")))
}

/// The biggest list file read back (a playlist of 10 000 songs is about 15 MB).
const MAX_FILE: u64 = 64 * 1024 * 1024;

pub fn read<T: DeserializeOwned>(name: &str) -> Option<T> {
    let bytes = crate::fsx::read_limited(&file(name)?, MAX_FILE).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// Upper bound for the cached lists and pages (the folder is pruned at start).
const LIMIT: u64 = 256 * 1024 * 1024;

/// Keep the list cache within its bound (call off the UI thread).
pub fn prune() {
    if let Some(dir) = dir() {
        crate::fsx::prune_dir(&dir, LIMIT);
    }
}

/// Store a list: private to this user (it shows what they listen to) and never half written.
pub fn write<T: Serialize>(name: &str, value: &T) {
    let Some(path) = file(name) else { return };
    match serde_json::to_vec(value) {
        Ok(bytes) => {
            if let Err(e) = crate::fsx::write_cache(&path, &bytes) {
                log::debug!("could not cache {name}: {e}");
            }
        }
        Err(e) => log::debug!("could not cache {name}: {e}"),
    }
}

/// Forget all cached account data (on logout).
pub fn clear() {
    if let Some(dir) = dir() {
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// Bytes in a folder, including everything below it.
fn folder_size(path: &std::path::Path) -> u64 {
    std::fs::read_dir(path)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| match e.metadata() {
            Ok(m) if m.is_dir() => folder_size(&e.path()),
            Ok(m) => m.len(),
            Err(_) => 0,
        })
        .sum()
}

/// Everything the app keeps to start fast: covers and the lists of the account.
pub fn total_size() -> u64 {
    [crate::net::cache_dir(), dir()]
        .into_iter()
        .flatten()
        .map(|p| folder_size(&p))
        .sum()
}

/// Delete all of it. (Settings and the sign-in are not part of the cache.)
pub fn clear_all() {
    for path in [crate::net::cache_dir(), dir()].into_iter().flatten() {
        let _ = std::fs::remove_dir_all(path);
    }
}
