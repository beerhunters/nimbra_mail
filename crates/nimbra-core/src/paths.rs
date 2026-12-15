//! Where the engine keeps its files: the settings, each account's encrypted store, and the
//! cache of signature images.
//!
//! The macOS app uses the folders it always has (`~/Library/Application Support/Nimbra`
//! and `~/Library/Caches/Nimbra`), which each module knows. Any other front end says where
//! its own folders are before it opens anything (`set`): the iOS app passes its sandbox's
//! Application Support and Caches folders. Once set, they stay for the life of the process.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use anyhow::{Result, bail};

struct Dirs {
    data: PathBuf,
    cache: PathBuf,
}

static DIRS: OnceLock<Dirs> = OnceLock::new();
static SHARED: OnceLock<PathBuf> = OnceLock::new();

/// Sets the folders for this process: `data` for settings and stores, `cache` for what can
/// be downloaded again. Both must be absolute. Setting the same ones again is fine; other
/// ones are refused, as files are already open in the first.
pub fn set(data: &Path, cache: &Path) -> Result<()> {
    if !data.is_absolute() || !cache.is_absolute() {
        bail!("The engine's folders must be absolute paths.");
    }
    let dirs = DIRS.get_or_init(|| Dirs {
        data: data.to_path_buf(),
        cache: cache.to_path_buf(),
    });
    if dirs.data != data || dirs.cache != cache {
        bail!("The engine's folders were already set to others in this process.");
    }
    Ok(())
}

/// Sets the folder for the senders' pictures store when it is not the data folder: the iOS
/// app's App Group, which its notification extension reads pictures from too
/// (`Store::read_shared`). The other stores stay in the data folder. Absolute. Setting the same one again is fine;
/// another is refused, as stores may already be open in the first.
pub fn set_shared(dir: &Path) -> Result<()> {
    if !dir.is_absolute() {
        bail!("The shared folder must be an absolute path.");
    }
    if SHARED.get_or_init(|| dir.to_path_buf()) != dir {
        bail!("The shared folder was already set to another in this process.");
    }
    Ok(())
}

/// The folder for the senders' pictures store, when a front end set one apart (`set_shared`).
pub fn shared_dir() -> Option<&'static Path> {
    SHARED.get().map(PathBuf::as_path)
}

/// The folder for settings and stores, when a front end set one.
pub fn data_dir() -> Option<&'static Path> {
    #[cfg(test)]
    LOOKED_UP.with(|n| n.set(n.get() + 1));
    DIRS.get().map(|dirs| dirs.data.as_path())
}

/// The folder for caches, when a front end set one.
pub fn cache_dir() -> Option<&'static Path> {
    #[cfg(test)]
    LOOKED_UP.with(|n| n.set(n.get() + 1));
    DIRS.get().map(|dirs| dirs.cache.as_path())
}

// Every file the engine reads or writes is found through `data_dir` or `cache_dir` (the
// Mac's folders are the fallback when they are `None`): tests count the lookups on their
// thread to show that something (a push peek) never reaches for a file.
#[cfg(test)]
thread_local! {
    static LOOKED_UP: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How many times this thread has asked where the files are.
#[cfg(test)]
pub(crate) fn looked_up() -> usize {
    LOOKED_UP.with(|n| n.get())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_folders_are_refused() {
        assert!(set(Path::new("relative"), Path::new("/tmp")).is_err());
    }
}
