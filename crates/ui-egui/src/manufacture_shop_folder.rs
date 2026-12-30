//! The setup form's one line for shop folders that can't be reached: the materials, the setup
//! templates and the fixture library are read from the folders in Preferences, and with the shop's
//! drive away each would say so in its own words. Which folders is in the hover.

use crate::manufacture_window::SetupForm;
use crate::ui_kit;
use crate::ui_kit::BackingTooltipExt as _;

/// What a reader keeps as its note when its folder can't be reached.
pub(crate) fn away() -> String {
    tr!("ui.cam_shop_feeds_unreachable").to_string()
}

/// Why something in `folder` could not be read, in shop words: `error` without the program's own,
/// or [`away`] when there is no such folder now. Asks the drive: for one that was just read.
pub(crate) fn why(folder: &str, error: &str) -> String {
    if std::path::Path::new(folder).is_dir() { crate::manufacture_window::shop_error(error).to_string() } else { away() }
}

/// The folders `f` could not reach, each once.
pub(crate) fn out_of_reach(f: &SetupForm) -> Vec<String> {
    let away = away();
    let read = [
        (&f.material.read_from, f.material.note.as_ref()),
        (&f.template.read, f.template.notes.iter().find(|n| **n == away)),
        (&Some(f.workholding.folder.clone()), f.workholding.library_note.as_ref()),
    ];
    let mut folders: Vec<String> = Vec::new();
    for (folder, note) in read {
        if let (Some(folder), true) = (folder, note == Some(&away))
            && !folders.contains(folder)
        {
            folders.push(folder.clone());
        }
    }
    folders
}

/// The line, while a folder is out of reach.
pub(crate) fn show(ui: &mut egui::Ui, folders: &[String]) {
    if !folders.is_empty() {
        ui_kit::status_line(ui, &away(), ui_kit::StatusTone::Warning).backing_on_hover_text(folders.join("\n"));
    }
}
