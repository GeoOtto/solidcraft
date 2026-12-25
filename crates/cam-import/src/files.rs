//! The job folder's files, read by relative path only.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

/// Where a job's files come from.
pub trait BundleFiles {
    /// The bytes of the file at `relative` (forward slashes, inside the folder), refused when it
    /// is longer than `max` bytes. The error is a sentence for the person.
    fn read(&self, relative: &str, max: u64) -> Result<Vec<u8>, String>;
}

/// Checks that `relative` names a file inside the folder: not empty, not absolute, no `..`, no
/// drive or backslash.
pub(crate) fn relative(relative: &str) -> Result<(), String> {
    let bad = relative.is_empty()
        || relative.len() > 1024
        || relative.contains('\\')
        || relative.contains(':')
        || relative.starts_with('/')
        || Path::new(relative).components().any(|c| !matches!(c, Component::Normal(_)));
    if bad { Err(format!("{relative:?} is not a file inside the job's folder")) } else { Ok(()) }
}

/// The path of the file at `rel` in the job folder `root`, for a caller that opens it itself (the
/// model): refused when it is not there, or lies outside the folder (a link may point out of it).
pub fn file_in(root: &Path, rel: &str) -> Result<PathBuf, String> {
    relative(rel)?;
    let inside = root.canonicalize().map_err(|e| format!("the job's folder can't be opened ({e})"))?;
    let real = inside.join(rel).canonicalize().map_err(|e| format!("{rel} can't be opened ({e})"))?;
    if !real.starts_with(&inside) {
        return Err(format!("{rel} is outside the job's folder"));
    }
    Ok(root.join(rel))
}

/// A job folder on disk.
pub struct FolderBundle {
    root: PathBuf,
}

impl FolderBundle {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        FolderBundle { root: root.into() }
    }
}

impl BundleFiles for FolderBundle {
    fn read(&self, rel: &str, max: u64) -> Result<Vec<u8>, String> {
        relative(rel)?;
        let root = self.root.canonicalize().map_err(|e| format!("the job's folder can't be opened ({e})"))?;
        let path = root.join(rel).canonicalize().map_err(|e| format!("{rel} can't be opened ({e})"))?;
        // A link inside the folder may still point out of it.
        if !path.starts_with(&root) {
            return Err(format!("{rel} is outside the job's folder"));
        }
        let file = std::fs::File::open(&path).map_err(|e| format!("{rel} can't be opened ({e})"))?;
        let mut bytes = Vec::new();
        // Read one byte past the limit, so a larger file is caught without reading it all.
        file.take(max.saturating_add(1)).read_to_end(&mut bytes).map_err(|e| format!("{rel} can't be read ({e})"))?;
        if bytes.len() as u64 > max {
            return Err(format!("{rel} is larger than {max} bytes"));
        }
        Ok(bytes)
    }
}

/// A job held in memory (tests, or a job received whole).
#[derive(Default)]
pub struct MemoryBundle {
    pub files: BTreeMap<String, Vec<u8>>,
}

impl BundleFiles for MemoryBundle {
    fn read(&self, rel: &str, max: u64) -> Result<Vec<u8>, String> {
        relative(rel)?;
        let bytes = self.files.get(rel).ok_or_else(|| format!("{rel} is not in the job's folder"))?;
        if bytes.len() as u64 > max {
            return Err(format!("{rel} is larger than {max} bytes"));
        }
        Ok(bytes.clone())
    }
}
