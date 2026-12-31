//! The shop's tool libraries as read from their folder, for every place that offers a library tool:
//! the Tools panel's picker and the operation forms' tool list. They are files on the shop's shared
//! drive, so a thread reads them, and what was read last shows while they are read again.

use std::sync::{Arc, OnceLock};

use serde_json::{Value, json};
use solidcraft_engine::cmd::manufacture_machine_library::ShopList;
use solidcraft_engine::cmd::manufacture_tool_files::ToolFiles;
use solidcraft_engine::doc::manufacture::model::Machine;

/// The shop's tool library folder, used by itself where Preferences names none: nobody has to pick
/// it (George, 2026-12-23).
const SHOP_FOLDER: &str = r"K:\SolidCraft Tool Library";

/// The most libraries read from a folder.
const MAX_LIBRARIES: usize = 200;

/// How old what was read may be before an operation form reads the libraries again.
const FRESH: std::time::Duration = std::time::Duration::from_secs(60);

/// Where the libraries are read from.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ReadFrom {
    pub(crate) folder: String,
    pub(crate) jobs: Vec<String>,
    /// The open design's file: a job file's link is kept relative to it.
    pub(crate) design: Option<String>,
}

/// One library as read: the name or path a link keeps, the name shown, and its tools.
#[derive(Clone, Debug)]
pub(crate) struct Library {
    pub(crate) link: String,
    pub(crate) name: String,
    pub(crate) job: bool,
    pub(crate) tools: Value,
}

/// Every library as read.
#[derive(Clone, Debug, Default)]
pub(crate) struct Read {
    pub(crate) libraries: Vec<Library>,
    /// Why the folder could not be read.
    pub(crate) no_folder: Option<String>,
    /// The libraries that could not be read, by name.
    pub(crate) failed: Vec<String>,
    pub(crate) problems: usize,
    pub(crate) left_out: Vec<String>,
}

impl ReadFrom {
    /// Read the folder's libraries, then the job files: a tool both hold shows from the shared
    /// one. The folder's are kept at `kept` on this PC: `first` gets those at once, before the
    /// shared drive is looked at, and only the files changed since are read from it, or `every`
    /// one of them.
    fn read(&self, kept: Option<&std::path::Path>, every: bool, first: impl FnOnce(Read)) -> Read {
        let folder = &self.folder;
        if folder.is_empty() {
            return self.with_jobs(Read::default());
        }
        let mut shop = ToolFiles::kept(folder, kept);
        if !shop.is_empty() {
            first(shared(&shop));
        }
        if every {
            shop.read_all_again();
        }
        let looked = shop.look();
        if looked == Ok(true)
            && let Some(kept) = kept
        {
            shop.keep(kept);
        }
        self.with_jobs(Read { no_folder: looked.err(), ..shared(&shop) })
    }

    /// `out` with the job files' tools after the folder's. Needs no design, only where the open
    /// one is.
    fn with_jobs(&self, mut out: Read) -> Read {
        let mut session = solidcraft_engine::Session::default();
        session.path = self.design.clone();
        for path in self.jobs.iter().take(MAX_LIBRARIES) {
            match session.execute("cam.tools.design_library", &json!({ "path": path })) {
                Ok(v) => {
                    out.problems += v["left_out"].as_u64().map_or(0, |n| usize::try_from(n).unwrap_or(usize::MAX));
                    let word = |key: &str| v[key].as_str().unwrap_or(path).to_string();
                    out.libraries.push(Library { link: word("library"), name: word("name"), job: true, tools: v["tools"].clone() });
                }
                Err(_) => out.failed.push(std::path::Path::new(path).file_name().map_or_else(|| path.clone(), |n| n.to_string_lossy().to_string())),
            }
        }
        out
    }
}

/// Where the folder's libraries are kept on this PC; tests keep nothing in the user's folder.
pub(crate) fn kept_path() -> Option<std::path::PathBuf> {
    if cfg!(test) { None } else { solidcraft_engine::cmd::manufacture_tool_files::kept_path() }
}

/// The folder's libraries as `files` holds them.
fn shared(files: &ToolFiles) -> Read {
    let (libraries, failed) = files.libraries();
    let mut out = Read { failed, ..Default::default() };
    for l in libraries.into_iter().take(MAX_LIBRARIES) {
        out.problems += l.left_out.len();
        out.left_out.extend(l.left_out.iter().map(|why| format!("{}: {why}", l.name)));
        out.libraries.push(Library { link: l.name.clone(), name: l.name, job: false, tools: l.tools });
    }
    out
}

/// The libraries being read: a thread puts them here.
pub(crate) type Slot = Arc<OnceLock<Arc<Read>>>;

/// What was read last, by any reader, kept while the app runs.
#[derive(Clone)]
struct Last {
    from: ReadFrom,
    read: Arc<Read>,
    /// When the shared drive was looked at; `None` for the copy kept on this PC, shown meanwhile.
    at: Option<web_time::Instant>,
}

fn last_id() -> egui::Id {
    egui::Id::unique("sc_cam_tool_shelf")
}

/// Whether the shop's own folder is there: a thread's answer, empty until it has one.
type Looked = Arc<OnceLock<bool>>;

fn looked_id() -> egui::Id {
    egui::Id::unique("sc_cam_tool_shop_folder")
}

/// Whether the shop's own folder was found, no until the answer is in. `look` runs once, on a
/// thread, and its answer is kept while the app runs: this is asked every frame, and a mapped drive
/// that doesn't answer (a laptop away from the shop) holds up whoever asks it.
fn shop_folder_there(ctx: &egui::Context, look: impl FnOnce() -> bool + Send + 'static) -> bool {
    if let Some(looked) = ctx.data(|d| d.get_temp::<Looked>(looked_id())) {
        return looked.get().copied().unwrap_or(false);
    }
    let looked = Looked::default();
    ctx.data_mut(|d| d.insert_temp(looked_id(), Arc::clone(&looked)));
    let (put, wake) = (Arc::clone(&looked), ctx.clone());
    let started = crate::worker::spawn("tool library folder", move || {
        let _ = put.set(look());
        wake.request_repaint();
    });
    if started.is_err() {
        // No threads (the browser): there is no shop drive to look on either.
        let _ = looked.set(false);
    }
    false
}

/// Whether the shop's own folder is still being looked for.
fn looking(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<Looked>(looked_id())).is_some_and(|l| l.get().is_none())
}

/// Look for the shop's folder once more if it wasn't there: the Tools panel's own reading again,
/// for a laptop that has since joined the shop's network. A look still waiting is left to finish.
pub(crate) fn look_again(ctx: &egui::Context) {
    let missing = ctx.data(|d| d.get_temp::<Looked>(looked_id())).is_some_and(|l| l.get() == Some(&false));
    if missing {
        ctx.data_mut(|d| d.remove_temp::<Looked>(looked_id()));
    }
}

/// Where the libraries are now: the folder in Preferences (the shop's own when none is set), the
/// other job files picked in the Tools panel, and the open design.
pub(crate) fn place(app: &mut crate::SolveApp, ctx: &egui::Context) -> ReadFrom {
    if app.preferences.cam_tool_library.trim().is_empty() && shop_folder_there(ctx, || std::path::Path::new(SHOP_FOLDER).is_dir()) {
        app.preferences.cam_tool_library = SHOP_FOLDER.to_string();
    }
    let jobs = crate::manufacture_tool_picker::remembered_jobs(ctx);
    ReadFrom { folder: app.preferences.cam_tool_library.trim().to_string(), jobs, design: app.session.path.clone() }
}

/// What was last read from `from`.
pub(crate) fn last(ctx: &egui::Context, from: &ReadFrom) -> Option<Arc<Read>> {
    ctx.data(|d| d.get_temp::<Last>(last_id())).filter(|l| l.from == *from).map(|l| l.read)
}

fn is_fresh(ctx: &egui::Context, from: &ReadFrom) -> bool {
    ctx.data(|d| d.get_temp::<Last>(last_id())).is_some_and(|l| l.from == *from && l.at.is_some_and(|at| at.elapsed() < FRESH))
}

/// Read the libraries on a thread, which wakes the window when they are in. Where no thread is to
/// be had (the browser has none) they are read here, and the slot is full already. `every` reads
/// also the files that look unchanged since the copy on this PC.
pub(crate) fn start(ctx: &egui::Context, from: ReadFrom, every: bool) -> Slot {
    let slot = Slot::default();
    let show = |ctx: &egui::Context, from: ReadFrom, read: Read, at: Option<web_time::Instant>| {
        let read = Arc::new(read);
        ctx.data_mut(|d| d.insert_temp(last_id(), Last { from, read: Arc::clone(&read), at }));
        read
    };
    let (put, asked, wake) = (Arc::clone(&slot), from.clone(), ctx.clone());
    let started = crate::worker::spawn("tool libraries", move || {
        let meanwhile = |read: Read| {
            // Never in place of what was read from the drive since the app started.
            if last(&wake, &asked).is_none() {
                show(&wake, asked.clone(), read, None);
                wake.request_repaint();
            }
        };
        // A panic is a folder that could not be read, never a panel that waits for ever.
        let read = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| asked.read(kept_path().as_deref(), every, meanwhile)));
        let read = read.unwrap_or_else(|_| Read { no_folder: Some(asked.folder.clone()), ..Default::default() });
        let _ = put.set(show(&wake, asked, read, Some(web_time::Instant::now())));
        wake.request_repaint();
    });
    if started.is_err() {
        let read = from.read(None, every, |_| {});
        let _ = slot.set(show(ctx, from, read, Some(web_time::Instant::now())));
    }
    slot
}

/// Letters and digits only, in lower case: how a machine and a library are compared.
fn squash(text: &str) -> String {
    text.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// How much of `library`'s name is in the names of a machine: the length of the longest part of it
/// with a number in it that is; 0 for none.
fn named_in(library: &str, names: [&str; 3]) -> usize {
    let names = names.map(squash);
    let parts = library.split(" - ").chain(library.split(|c: char| !c.is_alphanumeric())).map(squash);
    let its = parts.filter(|p| p.chars().count() >= 3 && p.chars().any(|c| c.is_ascii_digit()) && names.iter().any(|n| n.contains(p.as_str())));
    its.map(|p| p.chars().count()).max().unwrap_or(0)
}

/// Every name machine `m` goes by.
fn names_of(m: &Machine) -> [&str; 3] {
    [&m.id, &m.name, solidcraft_engine::cmd::machine_shown_name(&m.id, &m.name)]
}

/// Where a library's tools go in a list for `machine`; the lower first. The shop names its
/// libraries after the machine and whether the tools are in it ("500 - In Machine - 500", "VM3-A",
/// "_VF2ss"), so a part of the name with a number in it that is in the machine's own name makes it
/// that machine's, unless more of it is in the name of another of the shop's: "VM3" is in both
/// VM-3s, "VM3-A" in one. 0 is the library the machine names itself, or its tools in the machine;
/// 1 its other tools; 2 those out of the machine; [`OTHER`] is every other library, and all of them
/// when there is no machine.
pub(crate) fn rank(library: &str, machine: Option<&Machine>) -> u8 {
    let Some(machine) = machine else { return OTHER };
    if machine.tool_library.as_deref() == Some(library) {
        return 0;
    }
    let own = named_in(library, names_of(machine));
    let more = |m: &Machine| m.id != machine.id && named_in(library, names_of(m)) > own;
    let its = own > 0 && !SHOP.with_borrow(|shop| shop.machines.iter().any(|l| more(&l.machine)));
    let word = |w: &str| library.split(|c: char| !c.is_alphanumeric()).any(|p| p.eq_ignore_ascii_case(w));
    match (its, word("in"), word("out")) {
        (false, ..) => OTHER,
        (true, true, _) => 0,
        (true, false, false) => 1,
        (true, false, true) => 2,
    }
}

/// Whether `library` holds another of the shop's machines' tools, and not this one's: its tools are
/// set up for a spindle, a length and a pocket `machine` doesn't have.
pub(crate) fn elsewhere(library: &str, machine: Option<&Machine>) -> bool {
    let Some(here) = machine else { return false };
    let its = |m: &Machine| m.id != here.id && rank(library, Some(m)) != OTHER;
    rank(library, machine) == OTHER && SHOP.with_borrow(|shop| shop.machines.iter().any(|l| its(&l.machine)))
}

thread_local! {
    static SHOP: std::cell::RefCell<Arc<ShopList>> = std::cell::RefCell::new(Arc::new(ShopList::built_in()));
}

/// The shop's machines as listed now, for [`rank`] and [`elsewhere`].
pub(crate) fn machines_are(list: Option<&Arc<ShopList>>) {
    SHOP.replace(list.map_or_else(|| Arc::new(ShopList::built_in()), Arc::clone));
}

/// [`rank`] of a library that isn't the machine's.
pub(crate) const OTHER: u8 = 3;

/// One library tool as an operation form offers it.
#[derive(Clone, Debug)]
pub(crate) struct ShopTool {
    pub(crate) tool: solidcraft_engine::doc::manufacture::model::Tool,
    /// The tool as its library holds it.
    pub(crate) record: Value,
    /// The library a link names, and its name as shown.
    pub(crate) library: String,
    pub(crate) shown: String,
}

/// The library tools an operation form offers, and the read on its way.
#[derive(Clone, Debug, Default)]
pub(crate) struct Shelf {
    from: Option<ReadFrom>,
    pub(crate) tools: Arc<Vec<ShopTool>>,
    waiting: Option<Slot>,
    /// No folder is known yet, and the shop's own is being looked for.
    pub(crate) looking: bool,
}

impl Shelf {
    /// Whether nothing is known yet, only being read.
    pub(crate) fn reading(&self) -> bool {
        self.waiting.is_some() && self.tools.is_empty()
    }

    /// Show what was read last at once, and read the libraries again when that is old. Called every
    /// frame; it reads only when the form opens or the folder changes.
    pub(crate) fn refresh(&mut self, app: &mut crate::SolveApp, ctx: &egui::Context) {
        if let Some(read) = self.waiting.as_ref().and_then(|w| w.get()).cloned() {
            self.waiting = None;
            self.tools = Arc::new(tools_of(&read));
        }
        let from = place(app, ctx);
        self.looking = from.folder.is_empty() && looking(ctx);
        if self.from.as_ref() == Some(&from) {
            // The copy kept on this PC, while the shared drive is looked at.
            if self.reading()
                && let Some(read) = last(ctx, &from)
            {
                self.tools = Arc::new(tools_of(&read));
            }
            return;
        }
        self.tools = Arc::new(last(ctx, &from).map(|read| tools_of(&read)).unwrap_or_default());
        self.waiting = (!is_fresh(ctx, &from) && !(from.folder.is_empty() && from.jobs.is_empty())).then(|| start(ctx, from.clone(), false));
        self.from = Some(from);
    }

    #[cfg(test)]
    pub(crate) fn of(library: &str, tools: &[Value]) -> Shelf {
        let library = Library { link: library.into(), name: library.into(), job: false, tools: json!(tools) };
        Shelf { tools: Arc::new(tools_of(&Read { libraries: vec![library], ..Default::default() })), ..Default::default() }
    }
}

/// Every tool that reads as one, with the library it is in.
fn tools_of(read: &Read) -> Vec<ShopTool> {
    let of = |l: &Library| {
        let records = l.tools.as_array().cloned().unwrap_or_default();
        let (library, shown) = (l.link.clone(), l.name.clone());
        records.into_iter().filter_map(move |record| {
            let tool = serde_json::from_value(record.clone()).ok()?;
            Some(ShopTool { tool, record, library: library.clone(), shown: shown.clone() })
        })
    };
    read.libraries.iter().flat_map(of).collect()
}

#[cfg(test)]
#[path = "manufacture_tool_shelf_tests.rs"]
pub(crate) mod tests;
