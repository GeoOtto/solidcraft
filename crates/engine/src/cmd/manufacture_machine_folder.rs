//! Posting into the folder a machine reads its programs from (George, 2026-12-27: "I would also like
//! to be able to set it up to post directly to the machine folder"). A program there may be running:
//! none is moved, deleted or written over by itself. The setup sheet stays with the part.

use std::path::{Path, PathBuf};

use super::manufacture_filing::{copy_to_archive, listing};
use super::manufacture_output::{program_file, write_file};
use crate::params::bad;
use crate::{EngineError, Result};

/// What a refusal says when the machine's folder isn't there, or doesn't answer.
pub const NOT_REACHED: &str = "can't be reached";

/// What it says when that folder didn't take the program.
pub const NOT_WRITTEN: &str = "nothing was written to the machine's folder";

/// A machine's folder that a post writes into.
pub(super) struct MachineFolder {
    folder: PathBuf,
    /// A person said that the program there may be written over.
    replace: bool,
    there: Vec<String>,
}

impl MachineFolder {
    /// `folder` as it is now. One that can't be reached refuses the post, before anything is written.
    pub fn open(cmd: &str, folder: &str, replace: bool) -> Result<Self> {
        let folder = PathBuf::from(folder.trim());
        if folder.as_os_str().is_empty() || !folder.is_dir() {
            return Err(bad(cmd, format!("not posted: the machine's folder {} {NOT_REACHED}", folder.display())));
        }
        let there = listing(&folder)?;
        Ok(Self { folder, replace, there })
    }

    /// The names in it when it was opened.
    pub fn there(&self) -> &[String] {
        &self.there
    }

    /// The first of `files` (their names) that is there now and may not be written over.
    pub fn in_the_way(&self, files: &[String]) -> Result<Option<String>> {
        if self.replace {
            return Ok(None);
        }
        let there = listing(&self.folder)?;
        Ok(there.into_iter().find(|t| files.iter().any(|f| f.eq_ignore_ascii_case(t))))
    }

    /// Writes `programs` (name and text) into it. One that is written over is kept in the archive
    /// beside the part's `op_folder` first. Returns the files, and a line for each one kept.
    pub fn write(&self, op: Option<u32>, op_folder: &Path, programs: &[(String, &str)]) -> Result<(Vec<PathBuf>, Vec<String>)> {
        let (mut written, mut notes): (Vec<PathBuf>, Vec<String>) = (Vec::new(), Vec::new());
        let there = listing(&self.folder)?;
        for (name, text) in programs {
            // The one there is the same file however its name is spelled.
            let to = self.folder.join(there.iter().find(|t| t.eq_ignore_ascii_case(name)).unwrap_or(name));
            let text = program_file(text);
            let one = || {
                // It was asked for just now; one that turned up since may be running all the same.
                if !self.replace && to.exists() {
                    return Err(EngineError::Other(format!("{name} is there already")));
                }
                let same = std::fs::read(&to).is_ok_and(|old| old == text.as_bytes());
                let kept = if to.exists() && !same { Some(copy_to_archive(op, op_folder, &to)?) } else { None };
                if !same {
                    write_file(&to, text.as_bytes())?;
                }
                Ok::<_, EngineError>(kept)
            };
            match one() {
                Ok(kept) => notes.extend(kept.map(|k| format!("the {name} that was in the machine's folder is kept as {}", k.display()))),
                Err(e) if written.is_empty() => return Err(EngineError::Other(format!("not posted, {NOT_WRITTEN}: {e}"))),
                Err(e) => {
                    let done: Vec<String> = written.iter().filter_map(|f| f.file_name()).map(|f| f.to_string_lossy().into_owned()).collect();
                    return Err(EngineError::Other(format!("only {} was written to the machine's folder: {e}", done.join(", "))));
                }
            }
            written.push(to);
        }
        Ok((written, notes))
    }
}
