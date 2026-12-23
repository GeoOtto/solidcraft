//! The shop's tool library files as last read, kept on this PC. The folder is on a shared network
//! drive where every file opened costs a wait, and a laptop can be away from it: the last copy
//! shows at once, the folder is listed once, and only a file whose date or size changed is read
//! again. Only for showing and picking: whatever writes a library reads it from the folder itself.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use solidcraft_cam_library as library;

use super::manufacture_tools::{MAX_LISTED, is_other_file, left_out_lines, names_a_library, tools_json};

/// The most text kept on this PC; a folder with more is read from the drive each time.
const MAX_KEPT: usize = 128 * 1024 * 1024;

/// A file as it was when it was read: its text, and the date and size it had.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct KeptFile {
    /// Nanoseconds since 1970; `None` when the drive gives no date, and the file is read each time.
    modified: Option<u64>,
    len: u64,
    text: String,
}

impl KeptFile {
    fn reads(&self) -> bool {
        library::read(self.text.as_bytes()).is_ok()
    }
}

/// Whether a library's text can't be read as one.
fn damaged(text: &str) -> bool {
    names_a_library(text.as_bytes()) && library::read(text.as_bytes()).is_err()
}

/// The library folder's files, by library name.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ToolFiles {
    folder: String,
    files: BTreeMap<String, KeptFile>,
    /// The files that could not be read this time.
    #[serde(skip)]
    unread: Vec<String>,
}

/// One library of the folder: its tools, and a line for each tool left out of it.
#[derive(Clone, Debug)]
pub struct ToolFile {
    pub name: String,
    pub tools: Value,
    pub left_out: Vec<String>,
}

/// Where the last copy is kept on this PC.
pub fn kept_path() -> Option<PathBuf> {
    Some(crate::recovery::cache_dir()?.join("cam-tool-libraries.json"))
}

fn modified(meta: &std::fs::Metadata) -> Option<u64> {
    let since = meta.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?;
    u64::try_from(since.as_nanos()).ok()
}

impl ToolFiles {
    /// The copy at `kept`, when it is of `folder`; else one with nothing in it yet.
    pub fn kept(folder: &str, kept: Option<&Path>) -> ToolFiles {
        let read = kept
            .and_then(|path| crate::slicer_icon::read_capped(path, MAX_KEPT as u64 * 2))
            .and_then(|bytes| serde_json::from_slice::<ToolFiles>(&bytes).ok())
            .filter(|files| files.folder == folder);
        read.unwrap_or_else(|| ToolFiles { folder: folder.to_string(), ..Default::default() })
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// Have the next look read every file, also one whose date and size are as they were.
    pub fn read_all_again(&mut self) {
        for file in self.files.values_mut() {
            file.modified = None;
        }
    }

    /// Look at the folder, and read the files that are new or changed. Whether anything is
    /// different from before; `Err` when the folder can't be listed, and the copy stays as it was.
    pub fn look(&mut self) -> std::result::Result<bool, String> {
        let dir = Path::new(&self.folder);
        // The whole listing before anything is let go: one that breaks off partway is a folder that
        // can't be read, never libraries that are gone.
        let entries = std::fs::read_dir(dir).and_then(|entries| entries.take(MAX_LISTED).collect::<std::io::Result<Vec<_>>>());
        let entries = entries.map_err(|e| format!("{:?}: {e}", self.folder))?;
        let mut before = std::mem::take(&mut self.files);
        let had = before.len();
        let mut changed = !std::mem::take(&mut self.unread).is_empty();
        for entry in entries {
            let file = entry.file_name();
            let Some(name) = file.to_str().and_then(|n| n.strip_suffix(".json")) else { continue };
            if is_other_file(name) || solidcraft_doc::manufacture::library_file_name(name).is_err() {
                continue;
            }
            // On Windows the listing holds the date and size: nothing is opened for them.
            let Ok(meta) = entry.metadata() else {
                changed = true;
                self.not_read(name, before.remove(name));
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            let at = modified(&meta);
            let last = match before.remove(name) {
                Some(same) if at.is_some() && same.modified == at && same.len == meta.len() => {
                    self.files.insert(name.to_string(), same);
                    continue;
                }
                last => last,
            };
            changed = true;
            let text = crate::slicer_icon::read_capped(&entry.path(), library::MAX_FILE_BYTES as u64).and_then(|b| String::from_utf8(b).ok());
            match text {
                // Cut off partway, or damaged: as one that can't be read, while there is a good copy.
                Some(text) if last.as_ref().is_some_and(KeptFile::reads) && damaged(&text) => self.not_read(name, last),
                // Changed again while it was read: its text goes with no date, and it is read next time.
                Some(text) => {
                    let modified = at.filter(|_| text.len() as u64 == meta.len());
                    self.files.insert(name.to_string(), KeptFile { modified, len: meta.len(), text });
                }
                None => self.not_read(name, last),
            }
        }
        self.unread.sort();
        Ok(changed || had != self.files.len())
    }

    /// A file that is there and can't be read now: it is named as not read, and what was last read
    /// of it still shows.
    fn not_read(&mut self, name: &str, last: Option<KeptFile>) {
        self.unread.push(name.to_string());
        if let Some(last) = last {
            self.files.insert(name.to_string(), last);
        }
    }

    /// Keep this copy on this PC for the next start. A PC that can't keep it reads the folder again.
    pub fn keep(&self, path: &Path) {
        if self.files.values().map(|f| f.text.len()).sum::<usize>() > MAX_KEPT {
            return;
        }
        let kept = serde_json::to_vec(self).map_err(std::io::Error::other).and_then(|bytes| {
            path.parent().map_or(Ok(()), std::fs::create_dir_all)?;
            solidcraft_io::write_atomic(path, &bytes, false)
        });
        if let Err(e) = kept {
            log::warn!("the tool libraries could not be kept at {}: {e}", path.display());
        }
    }

    /// The names of the folder's libraries.
    pub fn names(&self) -> Vec<String> {
        self.files.iter().filter(|(_, f)| names_a_library(f.text.as_bytes())).map(|(name, _)| name.clone()).collect()
    }

    /// The libraries, by name, and the names of those that can't be read.
    pub fn libraries(&self) -> (Vec<ToolFile>, Vec<String>) {
        let mut out = Vec::new();
        let mut failed = self.unread.clone();
        for (name, file) in self.files.iter().filter(|(_, f)| names_a_library(f.text.as_bytes())) {
            match library::read(file.text.as_bytes()) {
                Ok(imported) => out.push(ToolFile { name: name.clone(), tools: tools_json(&imported), left_out: left_out_lines(&imported) }),
                Err(_) => failed.push(name.clone()),
            }
        }
        (out, failed)
    }
}

#[cfg(test)]
#[path = "manufacture_tool_files_tests.rs"]
mod tests;
