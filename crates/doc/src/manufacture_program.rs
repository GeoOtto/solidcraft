//! A saved NC program: what of a setup is posted, under which name and number, for which machine
//! and to where, and what came of it last time. One is made the first time a setup is posted; a copy
//! of it with fewer
//! toolpaths ticked splits roughing from finishing.

use serde::{Deserialize, Serialize};

use crate::manufacture::{MAX_NAME_CHARS, MAX_OPERATIONS, Refusal, name_is_valid};

/// NC programs a design may hold.
pub const MAX_NC_PROGRAMS: usize = 400;
/// Longest folder or file path a program holds, in bytes.
pub const MAX_FOLDER_BYTES: usize = 1024;
/// The highest program number a control takes (`O99999`).
pub const MAX_NUMBER: u32 = 99_999;

/// One saved program of a setup. What is not set follows the setup and the shop's standard, so a
/// setup renamed or moved to another machine posts right without a visit here.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct NcProgram {
    pub id: String,
    /// The setup whose toolpaths it posts.
    pub setup: String,
    /// The file's name without its ending. `None`: the shop's standard name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The program number. `None`: op x 100 + stage.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub number: Option<u32>,
    /// The stage of a copy: 2 for `OP50-2` beside the setup's own `OP50-1`. `None`: the setup's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage: Option<u32>,
    /// The machine it is posted for. `None`: the setup's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<String>,
    /// The folder it goes in. `None`: the op's folder of the job.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    /// The toolpaths ticked, by id. `None`: every one of the setup, also those added later.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operations: Option<Vec<String>>,
    /// It is a try of a part of the setup, run on its own, and its letter ([`TRY_LETTERS`]): it has the
    /// setup's own name and number, with the try's mark. `None`: the setup's program.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub try_as: Option<char>,
    /// It goes on with the part a stopped program left on the machine, from its first toolpath to
    /// the setup's end.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub restart: bool,
    /// Where it goes until it is proven. `None`: the machine's own folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub try_to: Option<PostTo>,
    /// Where it goes proven, or as a new revision. `None`: the part's folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proven_to: Option<PostTo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_post: Option<LastPost>,
}

/// What a try is of: rough, semi-finish, finish, drill, anything else.
pub const TRY_LETTERS: [char; 5] = ['R', 'S', 'F', 'D', 'T'];

/// Which folders a program is written into. The setup sheet always stays with the part.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PostTo {
    /// The folder its machine reads programs from.
    Machine,
    /// The op's folder of the part.
    Part,
    Both,
}

impl PostTo {
    pub fn machine(self) -> bool {
        self != PostTo::Part
    }

    pub fn part(self) -> bool {
        self != PostTo::Machine
    }
}

/// One thing a posted program was made from.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PostedFrom {
    /// What it is: `toolpath`, `part`, `fixture` and so on. Text, so that a design from a newer
    /// version opens: one that isn't known counts as changed.
    pub what: String,
    /// Which one: a toolpath's id, a body's or a fixture's name. Blank where there is only one.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub id: String,
    /// Two of them are the same thing unchanged only while this is the same. Blank for what could
    /// not be read, which is never unchanged.
    pub print: String,
}

/// What the last post wrote.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LastPost {
    /// When, as ISO 8601 UTC.
    pub at: String,
    /// The program's name as posted, with its try mark or revision (`700001_OP50-1AR3`).
    pub name: String,
    pub number: u32,
    /// The files written, the program run first; the setup sheet last.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
    /// Those of `files` that are in a machine's own folder, where one may be running.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub at_machine: Vec<String>,
    /// What it was made from, as one number: another one now says it was changed since.
    pub made_from: String,
    /// The same thing by thing, so that a design opened again can tell what was changed since. None
    /// saved: posted by a version that didn't say, and then only `made_from` is there to go by.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub from: Vec<PostedFrom>,
    /// The toolpaths in it, by id. None saved: posted by a version that didn't say.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub toolpaths: Vec<String>,
    /// The red lines it was posted with.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub alerts: Vec<String>,
    /// The toolpaths that should be in the file and are not, by name: not the ones ticked off.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub left_out: Vec<String>,
    /// No check had looked at these toolpaths when it was posted.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unchecked: bool,
    /// Posted as a try, as proven or as a new revision: posting the program again never goes over
    /// that file by itself.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub keep: bool,
    /// The design's file as it was posted from; none for a design not saved yet. Another one now
    /// says the design was saved on as another part, or moved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub design: Option<String>,
    /// How long the program runs at the least, s.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runs: Option<f64>,
}

impl NcProgram {
    /// Where a post of it goes: `proven` for a proven program or a new revision. One posted by a
    /// version that knew only the part's folder goes on there.
    pub fn goes_to(&self, proven: bool) -> PostTo {
        let before = self.last_post.as_ref().is_some_and(|l| l.at_machine.is_empty());
        let try_to = || self.try_to.unwrap_or(if before { PostTo::Part } else { PostTo::Machine });
        if proven { self.proven_to.unwrap_or(PostTo::Part) } else { try_to() }
    }

    /// Whether toolpath `id` of its setup goes in it.
    pub fn takes(&self, id: &str) -> bool {
        self.operations.as_ref().is_none_or(|ids| ids.iter().any(|x| x == id))
    }

    /// Why it can't be saved, in words for the person who typed it.
    pub fn check(&self) -> Result<(), Refusal> {
        if let Some(name) = &self.name
            && !(name_is_valid(name) && file_name_is_valid(name))
        {
            return Err(format!("a program's name is at most {MAX_NAME_CHARS} characters, with none of \\ / : * ? \" < > |"));
        }
        if self.number.is_some_and(|n| !(1..=MAX_NUMBER).contains(&n)) {
            return Err(format!("a program number is 1 to {MAX_NUMBER}"));
        }
        if self.stage.is_some_and(|n| n > MAX_NUMBER) {
            return Err("that stage is too high for a program's name".into());
        }
        if self.folder.as_ref().is_some_and(|f| f.trim().is_empty() || f.len() > MAX_FOLDER_BYTES) {
            return Err(format!("the folder must not be empty, and at most {MAX_FOLDER_BYTES} characters"));
        }
        if self.operations.as_ref().is_some_and(|o| o.len() > MAX_OPERATIONS) {
            return Err("too many toolpaths".into());
        }
        if self.try_as.is_some_and(|c| !TRY_LETTERS.contains(&c)) {
            return Err("a try is R (rough), S (semi-finish), F (finish), D (drill) or T (anything else)".into());
        }
        Ok(())
    }
}

/// Whether Windows takes `name` as a file's name.
fn file_name_is_valid(name: &str) -> bool {
    let name = name.trim();
    !name.ends_with('.') && !name.chars().any(|c| c.is_control() || "\\/:*?\"<>|".contains(c))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_takes_its_ticked_toolpaths_or_all_of_them() {
        let all = NcProgram::default();
        assert!(all.takes("op-1"));
        let some = NcProgram { operations: Some(vec!["op-1".into()]), ..NcProgram::default() };
        assert!(some.takes("op-1") && !some.takes("op-2"));
    }

    #[test]
    fn a_name_no_file_can_have_a_number_no_control_takes_and_no_folder_are_refused() {
        let ok = NcProgram { name: Some("700001_OP50-1A".into()), number: Some(5001), folder: Some("K:\\x".into()), ..NcProgram::default() };
        assert_eq!(ok.check(), Ok(()));
        for name in ["", "a/b", "a:b", "ends.", "a\nb"] {
            assert!(NcProgram { name: Some(name.into()), ..ok.clone() }.check().is_err(), "{name:?}");
        }
        for number in [0, 100_000] {
            assert!(NcProgram { number: Some(number), ..ok.clone() }.check().is_err());
        }
        for (letter, taken) in [('R', true), ('T', true), ('A', false), ('r', false)] {
            assert_eq!(NcProgram { try_as: Some(letter), ..ok.clone() }.check().is_ok(), taken, "{letter}");
        }
        assert!(NcProgram { folder: Some(" ".into()), ..ok }.check().is_err());
    }

    #[test]
    fn what_is_not_set_is_not_saved() {
        let p = NcProgram { id: "nc-1".into(), setup: "setup-1".into(), ..NcProgram::default() };
        let json = serde_json::to_string(&p).unwrap();
        assert_eq!(json, r#"{"id":"nc-1","setup":"setup-1"}"#);
        // A design from before the tries: every program in it is the setup's own.
        assert_eq!(serde_json::from_str::<NcProgram>(&json).unwrap(), p);
        let rough = NcProgram { try_as: Some('R'), ..p };
        let json = serde_json::to_string(&rough).unwrap();
        assert_eq!(json, r#"{"id":"nc-1","setup":"setup-1","try_as":"R"}"#);
        assert_eq!(serde_json::from_str::<NcProgram>(&json).unwrap(), rough);
        let goes_on = NcProgram { restart: true, ..rough };
        let json = serde_json::to_string(&goes_on).unwrap();
        assert_eq!(json, r#"{"id":"nc-1","setup":"setup-1","try_as":"R","restart":true}"#);
        assert_eq!(serde_json::from_str::<NcProgram>(&json).unwrap(), goes_on);
    }
}
