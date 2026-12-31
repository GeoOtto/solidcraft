//! A setup's workholding drawn with the model: the vises, risers, plates and parallels of the
//! setup being edited (with the fixtures as picked in its form), else of the setup or operation
//! picked in the Manufacture tree, as a see-through solid in a muted grey (George, 2026-12-08:
//! "a low opacity solid"; see-through edges alone were disorienting, 2026-12-07), so the part
//! reads through them. An eye in the view's corner hides them, and a slider beside it sets how
//! solid they are (100% is opaque). The engine places and meshes them in design coordinates (`shown_fixtures`);
//! nothing here measures or decides geometry.
//!
//! Reading a fixture's model is slow the first time (a STEP import), so it runs on a thread of its
//! own and the view draws once it is in; the last setup's answer is kept until something about it
//! changes.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use web_time::Instant;

use solidcraft_engine::cmd::manufacture_fixture_piece::{PieceNow, piece_bodies, piece_elsewhere, piece_now};
use solidcraft_engine::cmd::manufacture_fixture_solids::StockBox;
use solidcraft_engine::cmd::manufacture_fixture_view::{ShownFixtures, shown_with_part};
use solidcraft_engine::cmd::manufacture_soft_jaws;
use solidcraft_engine::doc::Document;
use solidcraft_engine::doc::manufacture::model::{DesignPiece, FixtureUse, Setup, Stock};
use solidcraft_engine::geom::Mesh;
use solidcraft_kernel::api::Vec3;
use solidcraft_theme::Tokens;

use crate::SolveApp;
use crate::gpu::GpuScene;
use crate::manufacture_warnings::Line;
use crate::manufacture_window::{Form, Pick};
use crate::ui_kit::BackingTooltipExt as _;

/// The fixtures' opacity at the start, in percent: the part still reads through them, but the
/// vise is plainly there (35 % drew it too faint to see at a glance, Bill's hands-on 2026-12-19).
pub(crate) const DEFAULT_OPACITY: u8 = 60;

/// How solid the fixtures are drawn, in percent (100 opaque): kept in Preferences
/// (`cam_fixture_opacity`), so it comes back on the next start.
pub(crate) fn opacity(app: &SolveApp) -> u8 {
    app.preferences.cam_fixture_opacity.clamp(LEAST_OPACITY, 100)
}

/// The least opacity the slider gives, so a fixture never disappears without the eye.
const LEAST_OPACITY: u8 = 10;

/// The least alpha of a fixture's edges, percent: the outline stays clear at any opacity, so a
/// see-through vise never fades out of sight.
const LEAST_EDGE: u32 = 85;

/// The alpha of the fixtures' faces and of their edges at `opacity` percent: the edges much
/// stronger than the faces, so a see-through fixture keeps a clear outline.
pub(crate) fn alphas(opacity: u8) -> (u8, u8) {
    let o = u32::from(opacity.clamp(LEAST_OPACITY, 100));
    let face = o * 255 / 100;
    let edge = (o * 2).clamp(LEAST_EDGE, 100) * 255 / 100;
    (u8::try_from(face).unwrap_or(u8::MAX), u8::try_from(edge).unwrap_or(u8::MAX))
}

/// The shop's fixture library when Preferences names none: the shop's own build only
/// (`shop-build`; George's shop keeps it there, 2026-12-07), used only when the folder is there.
const SHOP_LIBRARY: &str = r"K:\Fixtures\models";

/// How long an answer about the shop folder stands before the drive is asked again.
const SHOP_LIBRARY_RECHECK: Duration = Duration::from_secs(30);

/// The fixture library folder: the one in Preferences, else (in the shop's build on Windows) the
/// shop's when this computer has it, else none (empty). `wait` asks the drive now when its last
/// answer is old (the setup form, once when it opens); without it the drawing, every frame, takes
/// the last answer and has the drive asked again on a thread of its own.
pub(crate) fn library_folder(app: &SolveApp, wait: bool) -> String {
    folder_of(&app.preferences, wait)
}

/// [`library_folder`] from the preferences alone: the one reader of the preference, so the form,
/// the view, Generate and the templates never look in different places.
pub(crate) fn folder_of(prefs: &crate::prefs::Prefs, wait: bool) -> String {
    let set = prefs.cam_fixture_library.trim();
    if !set.is_empty() {
        return set.to_string();
    }
    #[cfg(test)]
    if let Some(shop) = TEST_SHOP.with(|s| s.borrow().clone()) {
        return shop;
    }
    if cfg!(all(windows, feature = "shop-build")) && shop_library_there(wait) { SHOP_LIBRARY.to_string() } else { String::new() }
}

/// A folder set in Preferences with no library in it, where the folder it is in has one (George's
/// home PC, 12-24: set to a folder inside the shop's library, it read as if the shop had no vises):
/// Preferences is put on that one. Returns the folder as it was and as it is now, to be said.
/// Reads the drive: for a form that is opening.
pub(crate) fn settle_folder(app: &mut SolveApp) -> Option<(String, String)> {
    let set = app.preferences.cam_fixture_library.trim().to_string();
    let listed = |folder: &Path| folder.join(solidcraft_engine::cmd::manufacture_pick::LIBRARY_FILE).is_file();
    let up = Path::new(&set).parent().filter(|up| !set.is_empty() && !up.as_os_str().is_empty())?;
    if listed(Path::new(&set)) || !listed(up) {
        return None;
    }
    let now = up.to_string_lossy().into_owned();
    app.preferences.cam_fixture_library.clone_from(&now);
    Some((set, now))
}

#[cfg(test)]
thread_local! {
    /// The shop's own library folder in a test, as K: is on the shop's computers.
    pub(crate) static TEST_SHOP: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

/// What the drive has answered to "is the shop folder there?" since the app opened.
#[derive(Clone, Copy, Debug, Default)]
struct ShopDrive {
    /// The last answer and when it was given; `None`: not asked yet.
    last: Option<(Instant, bool)>,
    /// Whether it was ever there.
    seen: bool,
}

impl ShopDrive {
    fn answered(&mut self, at: Instant, there: bool) {
        self.last = Some((at, there));
        self.seen |= there;
    }

    /// Whether a blank preference means the shop's folder. Only a drive that has answered "not
    /// there", and never was there, says this is not a shop computer. Before the first answer, and
    /// while K: is away for a moment, it is still the shop's folder: a fixture that can't be read
    /// from it is named in red, never left out unsaid.
    fn is_shop(&self) -> bool {
        self.seen || self.last.is_none_or(|(_, there)| there)
    }

    /// Whether the drive is worth asking (again): never once it was there.
    fn ask(&self) -> bool {
        !self.seen && self.last.is_none_or(|(at, _)| at.elapsed() >= SHOP_LIBRARY_RECHECK)
    }
}

static SHOP_DRIVE: Mutex<ShopDrive> = Mutex::new(ShopDrive { last: None, seen: false });

/// Whether the drive is being asked on a thread now.
static SHOP_ASKING: AtomicBool = AtomicBool::new(false);

/// Whether a blank preference means the shop library folder ([`ShopDrive::is_shop`]). K: is a
/// network drive, slow or away at times, so until it was there once it is asked at most every
/// [`SHOP_LIBRARY_RECHECK`]; see [`library_folder`] for `wait`.
fn shop_library_there(wait: bool) -> bool {
    let known = || SHOP_DRIVE.lock().map(|d| *d).unwrap_or_default();
    let ask = || {
        let there = Path::new(SHOP_LIBRARY).is_dir();
        if let Ok(mut d) = SHOP_DRIVE.lock() {
            d.answered(Instant::now(), there);
        }
    };
    if !known().ask() {
        return known().is_shop();
    }
    if wait {
        ask();
    } else if !SHOP_ASKING.swap(true, Ordering::AcqRel) {
        let spawned = std::thread::Builder::new().name("fixture library folder".into()).spawn(move || {
            ask();
            SHOP_ASKING.store(false, Ordering::Release);
        });
        if spawned.is_err() {
            SHOP_ASKING.store(false, Ordering::Release);
        }
    }
    known().is_shop()
}

/// What is drawn for one setup, by what it was worked out from.
enum Answer {
    Working,
    Done(Arc<Result<ShownFixtures, String>>),
}

/// What is drawn and being drawn, one for the window.
struct Drawing {
    /// The last setup worked out: its key and answer.
    last: Mutex<Option<(String, Answer)>>,
    /// Whether a drawing is being worked out on its thread now: one at a time, so typing in a size
    /// box doesn't start a read per key; the newest setup is started once it is done.
    busy: AtomicBool,
    /// The last drawing worked out, kept on screen while the next one is worked out.
    shown: Mutex<Option<Arc<Result<ShownFixtures, String>>>>,
    /// Whether the eye in the view's corner hides the fixtures. Off at the start.
    hidden: AtomicBool,
}

impl Drawing {
    const fn new() -> Self {
        Self { last: Mutex::new(None), busy: AtomicBool::new(false), shown: Mutex::new(None), hidden: AtomicBool::new(false) }
    }
}

#[cfg(not(test))]
fn drawing() -> &'static Drawing {
    static DRAWING: Drawing = Drawing::new();
    &DRAWING
}

/// Tests run beside each other, each on its own thread: each has its own window's drawing.
#[cfg(test)]
fn drawing() -> &'static Drawing {
    thread_local! {
        static DRAWING: &'static Drawing = Box::leak(Box::new(Drawing::new()));
    }
    DRAWING.with(|d| *d)
}

/// The setup whose workholding is drawn: the one in the open setup form (its fixtures as picked
/// there, once it has been made), else the picked setup, else the picked operation's.
pub(crate) fn shown_setup(app: &SolveApp) -> Option<(Setup, Option<StockBox>)> {
    let w = app.manufacture.as_ref().filter(|w| w.is_on(&app.session.document_id))?;
    let mfg = &app.session.doc.manufacture;
    if let Some(Form::Setup(f)) = &w.form {
        let uses = || {
            let list = crate::manufacture_workholding::list_param(&app.session.doc, &f.workholding).ok()?;
            serde_json::from_value::<Vec<FixtureUse>>(list).ok()
        };
        // As the form's rows make it, a new setup too.
        if let Some((params, Some(p))) = &f.preview
            && let Some(made) = &p.made
        {
            let (mut setup, stock_box) = made.as_ref().clone();
            // A row that does not read, a size left blank say, keeps the stock and zero as they
            // were; a fixture added or taken out shows all the same. One that needs the stock's
            // box waits when there is none.
            let boxed = stock_box.is_some() || !matches!(setup.stock, Stock::Body { .. } | Stock::FromSetup { .. });
            if params.is_null()
                && boxed
                && let Some(now) = uses()
            {
                setup.workholding = now;
            }
            if setup.workholding.iter().any(|u| u.piece.is_some() || u.jaws.is_some()) {
                setup = followed(app, setup).0;
            }
            return Some((setup, stock_box));
        }
        let mut setup = mfg.setup(f.editing.as_deref()?)?.clone();
        setup.workholding = uses()?;
        return Some(followed(app, setup));
    }
    let setup = match w.pick.as_ref()? {
        Pick::Setup(id) => mfg.setup(id).cloned(),
        Pick::Operation(op) => mfg.find_operation(op).and_then(|(si, _)| mfg.setups.get(si)).cloned(),
    };
    setup.map(|s| followed(app, s))
}

/// `setup` with its joined vises where the points they are joined to are now, and its pieces that
/// are components of the design as they are there, with the box of a stock that has none of its own
/// (a body, or what an earlier setup left). Kept till the design or the setup changes: this is
/// asked every frame.
fn followed(app: &SolveApp, setup: Setup) -> (Setup, Option<StockBox>) {
    static KEPT: Mutex<Option<(String, (Setup, Option<StockBox>))>> = Mutex::new(None);
    let moves = setup.workholding.iter().any(|u| u.joined.is_some() || u.joint.is_some() || u.piece.is_some() || u.jaws.is_some());
    let boxless = matches!(setup.stock, Stock::Body { .. } | Stock::FromSetup { .. });
    if setup.workholding.is_empty() || !(moves || boxless) {
        return (setup, None);
    }
    let key = serde_json::to_string(&(app.session.document_id.to_string(), app.session.doc_revision(), &setup)).ok();
    let mut kept = KEPT.lock().ok();
    if let Some((k, now)) = kept.as_deref().and_then(Option::as_ref)
        && Some(k) == key.as_ref()
    {
        return now.clone();
    }
    let (now, stock_box) = solidcraft_engine::cmd::manufacture_stock_joint::follow_boxed(&app.session, &setup);
    let now = (now.into_owned(), stock_box);
    if let (Some(kept), Some(key)) = (kept.as_deref_mut(), key) {
        *kept = Some((key, now.clone()));
    }
    now
}

/// The part as it is now, for a setup with soft jaws cut to it: the design and its revision, which
/// change the drawing's key, and the model. `None` for every other setup, whose fixtures don't
/// depend on the part.
type CutTo = Option<(String, u64)>;

fn cut_to(app: &SolveApp, setup: &Setup) -> CutTo {
    manufacture_soft_jaws::wanted(&setup.workholding).then(|| (app.session.document_id.to_string(), app.session.doc_revision()))
}

/// What a drawing is worked out from, as its key.
fn key_of(app: &SolveApp, setup: &Setup, stock_box: Option<&StockBox>, folder: &str) -> Option<String> {
    let cut = cut_to(app, setup);
    serde_json::to_string(&(&setup.workholding, &setup.stock, &setup.wcs, &stock_box, folder, cut.as_ref().map(|c| (c, &setup.part_bodies)))).ok()
}

/// The answer for `setup`, started on a thread when it is not known yet. While it is worked out,
/// the last drawing (of this or an earlier setup), else `None`.
fn answer(
    app: &SolveApp,
    ctx: &egui::Context,
    (setup, stock_box): (Setup, Option<StockBox>),
    folder: String,
) -> Option<Arc<Result<ShownFixtures, String>>> {
    let key = key_of(app, &setup, stock_box.as_ref(), &folder)?;
    // Taken once: the thread below fills the same one.
    let drawing = drawing();
    let shown = || drawing.shown.lock().ok().and_then(|s| s.clone());
    let mut last = drawing.last.lock().ok()?;
    if let Some((k, a)) = last.as_ref()
        && *k == key
    {
        return match a {
            Answer::Working => shown(),
            Answer::Done(r) => Some(r.clone()),
        };
    }
    if drawing.busy.swap(true, Ordering::AcqRel) {
        drop(last);
        return shown();
    }
    *last = Some((key.clone(), Answer::Working));
    drop(last);
    let world = cut_to(app, &setup).and_then(|_| app.session.world_state().ok());
    let work = move || {
        let held = world.map(|st| manufacture_soft_jaws::held(&setup, &st)).unwrap_or_default();
        let dir = (!folder.is_empty()).then(|| PathBuf::from(&folder));
        shown_with_part(&setup, &held, dir.as_deref(), stock_box, &|| false)
    };
    let store = move |r: Result<ShownFixtures, String>| {
        let r = Arc::new(r);
        if let Ok(mut last) = drawing.last.lock()
            && last.as_ref().is_some_and(|(k, _)| *k == key)
        {
            *last = Some((key, Answer::Done(r.clone())));
        }
        if let Ok(mut s) = drawing.shown.lock() {
            *s = Some(r);
        }
        drawing.busy.store(false, Ordering::Release);
    };
    #[cfg(not(target_arch = "wasm32"))]
    {
        let ctx = ctx.clone();
        let spawned = std::thread::Builder::new().name("fixture view".into()).spawn(move || {
            store(work());
            ctx.request_repaint();
        });
        if spawned.is_err() {
            if let Ok(mut last) = drawing.last.lock() {
                *last = None;
            }
            drawing.busy.store(false, Ordering::Release);
        }
        shown()
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = ctx;
        store(work());
        shown()
    }
}

/// Draws the fixtures again if the eye hid them: a click is about to be asked for on one.
pub(crate) fn unhide() {
    drawing().hidden.store(false, Ordering::Release);
}

/// Whether the fixtures are drawn: a click means one only where it is seen.
pub(crate) fn drawn() -> bool {
    !drawing().hidden.load(Ordering::Acquire)
}

/// The answer drawn now, without starting any work: for the shown setup when it is in, else the
/// last one while that is worked out; `None` with no setup or no workholding shown.
fn current(app: &SolveApp) -> Option<Arc<Result<ShownFixtures, String>>> {
    let (setup, stock_box) = shown_setup(app).filter(|(s, _)| !s.workholding.is_empty())?;
    let key = key_of(app, &setup, stock_box.as_ref(), &library_folder(app, false))?;
    if let Some((k, Answer::Done(r))) = drawing().last.lock().ok()?.as_ref()
        && *k == key
    {
        return Some(r.clone());
    }
    drawing().shown.lock().ok().and_then(|s| s.clone())
}

/// What of the shown fixtures is not drawn here, by use id.
#[derive(Debug, Default, Hash, PartialEq)]
pub(crate) struct NotDrawn {
    /// The whole of these: hidden one by one with the eye on their card in the open setup form, or
    /// their component shows in the design, which would be drawn twice.
    fixtures: Vec<String>,
    /// The soft jaws of these, whose component shows in the design.
    jaws: Vec<String>,
}

fn not_drawn(app: &SolveApp) -> NotDrawn {
    let mut out = NotDrawn::default();
    if let Some(Form::Setup(f)) = app.manufacture.as_ref().filter(|w| w.is_on(&app.session.document_id)).and_then(|w| w.form.as_ref()) {
        out.fixtures = f.workholding.hidden.clone();
    }
    // Only a design with such a piece pays for the setup drawn now.
    let pieces = |u: &FixtureUse| u.piece.is_some() || u.jaws.is_some();
    if app.session.doc.manufacture.setups.iter().flat_map(|x| &x.workholding).any(pieces)
        && let Some((setup, _)) = shown_setup(app)
    {
        let shows = |p: &Option<DesignPiece>| p.as_ref().is_some_and(|p| piece_state(app, p).1.iter().any(|b| app.session.body_visible(b)));
        for u in &setup.workholding {
            if shows(&u.piece) {
                out.fixtures.push(u.use_id().to_string());
            }
            if shows(&u.jaws) {
                out.jaws.push(u.use_id().to_string());
            }
        }
    }
    out
}

/// What `piece`'s component is now against what it was made as, its bodies' names, and whether it
/// was moved from where the setup has it, kept till the design changes: the cards and the view ask
/// on every frame.
pub(crate) fn piece_state(app: &SolveApp, piece: &DesignPiece) -> (PieceNow, Vec<String>, bool) {
    type Kept = ((String, u64, Weak<Document>), Vec<(DesignPiece, (PieceNow, Vec<String>, bool))>);
    static KEPT: Mutex<Option<Kept>> = Mutex::new(None);
    // The document itself too: undo puts another one in without a new revision.
    let design = (app.session.document_id.to_string(), app.session.doc_revision(), Arc::downgrade(&app.session.doc));
    let same = |of: &(String, u64, Weak<Document>)| (&of.0, of.1) == (&design.0, design.1) && of.2.ptr_eq(&design.2);
    let mut kept = KEPT.lock().ok();
    if let Some((of, all)) = kept.as_deref().and_then(Option::as_ref)
        && same(of)
        && let Some((_, now)) = all.iter().find(|(p, _)| p == piece)
    {
        return now.clone();
    }
    let now = (piece_now(&app.session, piece), piece_bodies(&app.session, piece), piece_elsewhere(&app.session, piece));
    if let Some(kept) = kept.as_deref_mut() {
        if kept.as_ref().is_none_or(|(of, _)| !same(of)) {
            *kept = Some((design, Vec::new()));
        }
        if let Some((_, all)) = kept {
            all.push((piece.clone(), now.clone()));
        }
    }
    now
}

/// What the model scene's fixtures depend on, for its cache key.
pub(crate) fn scene_key(app: &SolveApp) -> (bool, usize, u8, NotDrawn) {
    let hidden = drawing().hidden.load(Ordering::Acquire);
    if hidden {
        return (true, 0, 0, NotDrawn::default());
    }
    (false, current(app).map_or(0, |a| Arc::as_ptr(&a) as usize), opacity(app), not_drawn(app))
}

/// A box's faces: each one's outward normal and its corners, counter-clockwise from outside.
const BOX_FACES: [([f64; 3], [usize; 4]); 6] = [
    ([-1.0, 0.0, 0.0], [0, 4, 6, 2]),
    ([1.0, 0.0, 0.0], [1, 3, 7, 5]),
    ([0.0, -1.0, 0.0], [0, 1, 5, 4]),
    ([0.0, 1.0, 0.0], [2, 6, 7, 3]),
    ([0.0, 0.0, -1.0], [0, 2, 3, 1]),
    ([0.0, 0.0, 1.0], [4, 5, 7, 6]),
];

/// Corner `i` of the box from `lo` to `hi`: bit 0 its high X, bit 1 its high Y, bit 2 its high Z.
fn box_corner(lo: &[f64; 3], hi: &[f64; 3], i: usize) -> [f64; 3] {
    [if i & 1 == 0 { lo[0] } else { hi[0] }, if i & 2 == 0 { lo[1] } else { hi[1] }, if i & 4 == 0 { lo[2] } else { hi[2] }]
}

/// `p` and the direction `v` by a matrix by columns.
fn placed(to: &[[f64; 4]; 4], p: [f64; 3]) -> [f64; 3] {
    std::array::from_fn(|r| to[0][r] * p[0] + to[1][r] * p[1] + to[2][r] * p[2] + to[3][r])
}

fn turned(to: &[[f64; 4]; 4], v: [f64; 3]) -> [f64; 3] {
    std::array::from_fn(|r| to[0][r] * v[0] + to[1][r] * v[1] + to[2][r] * v[2])
}

/// What `meets` says of each of the fixtures drawn now, in design coordinates, told whether they
/// are see-through.
pub(crate) fn met<T>(app: &SolveApp, meets: &mut dyn FnMut(&Mesh, bool) -> Option<T>) -> Vec<T> {
    if drawing().hidden.load(Ordering::Acquire) || crate::manufacture_fixture_library::model_alone(app) {
        return Vec::new();
    }
    let Some(answer) = current(app) else { return Vec::new() };
    let Ok(shown) = answer.as_ref() else { return Vec::new() };
    let not = not_drawn(app);
    let see_through = opacity(app) < 100;
    let mut out = Vec::new();
    for (k, (fixture, mesh)) in shown.meshes.iter().enumerate() {
        let elsewhere = not.fixtures.contains(fixture) || not.jaws.contains(fixture) && shown.cut_jaws.contains(&k);
        out.extend((!elsewhere).then(|| meets(mesh, see_through)).flatten());
    }
    for (_, lo, hi) in shown.boxes.iter().filter(|(fixture, ..)| !not.fixtures.contains(fixture)) {
        let mut mesh = Mesh::default();
        for (face, (first, (normal, corners))) in (0_u32..).zip((0_u32..).step_by(4).zip(BOX_FACES)) {
            mesh.positions.extend(corners.map(|i| Vec3::from(placed(&shown.to_design, box_corner(lo, hi, i)))));
            mesh.normals.extend([Vec3::from(turned(&shown.to_design, normal)); 4]);
            mesh.push_triangle([first, first + 1, first + 2], face);
            mesh.push_triangle([first, first + 2, first + 3], face);
        }
        out.extend(meets(&mesh, see_through));
    }
    out
}

/// The shown setup's fixtures into the model scene: their triangles shaded in the colors
/// their model files give them (a muted grey where a file gives none), their
/// own edges, and the parallels as boxes; all depth-tested, so the part hides what is behind it.
pub(crate) fn add_to_scene(app: &SolveApp, sc: &mut GpuScene) {
    // A library fixture being edited is shown alone.
    if drawing().hidden.load(Ordering::Acquire) || crate::manufacture_fixture_library::model_alone(app) {
        return;
    }
    let Some(answer) = current(app) else { return };
    let Ok(shown) = answer.as_ref() else { return };
    let not = not_drawn(app);
    let drawn = |fixture: &String| !not.fixtures.contains(fixture);
    let tk = Tokens::get();
    // The body colour a little darkened: a grey of the model's own hue that reads behind the part
    // and still stands out from the background.
    let dim = |c: u8| (f32::from(c) * 0.8) as u8;
    let opacity = opacity(app);
    let (face_alpha, edge_alpha) = alphas(opacity);
    let solid = opacity >= 100;
    let fill = sc.color([dim(tk.body.r()), dim(tk.body.g()), dim(tk.body.b()), face_alpha]);
    let edge = sc.color([tk.body_edge.r(), tk.body_edge.g(), tk.body_edge.b(), edge_alpha]);
    let shaded = app.ui.visual_style != 2;
    // Opaque, or see-through like glass (far sides first): fixtures are closed solids.
    let face = |sc: &mut GpuScene, p: [f32; 3], n: [f32; 3], fill| if solid { sc.tri(p, n, fill) } else { sc.glass_tri(p, n, fill) };
    let jaw_in_design = |k: usize, fixture: &String| not.jaws.contains(fixture) && shown.cut_jaws.contains(&k);
    for (at, (_, m)) in shown.meshes.iter().enumerate().filter(|(k, (fixture, _))| drawn(fixture) && !jaw_in_design(*k, fixture)) {
        if shaded {
            let look = shown.looks.get(at);
            // Triangles come face by face: a color is looked up once for each run.
            let mut last = (None, fill);
            for (k, t) in m.triangle_indices().iter().enumerate() {
                let on = m.tri_face.get(k).copied();
                if last.0 != Some(on) {
                    let own = look.and_then(|l| on.map_or(l.body, |f| l.at(f)));
                    last = (Some(on), own.map_or(fill, |[r, g, b]| sc.color([r, g, b, face_alpha])));
                }
                for k in t {
                    let i = *k as usize;
                    if let (Some(p), Some(n)) = (m.positions.get(i), m.normals.get(i)) {
                        face(sc, p.to_f32(), n.to_f32(), last.1);
                    }
                }
            }
        }
        for (ei, e) in m.edges.iter().enumerate() {
            if m.shaded_edge_visible(ei) {
                for w in e.windows(2) {
                    sc.line(w[0].to_f32(), w[1].to_f32(), edge, 1.3, false);
                }
            }
        }
    }
    let to = &shown.to_design;
    let place = |p: [f64; 3]| placed(to, p).map(|x| x as f32);
    let turn = |v: [f64; 3]| turned(to, v).map(|x| x as f32);
    for (_, lo, hi) in shown.boxes.iter().filter(|(fixture, ..)| drawn(fixture)) {
        let corner = |i: usize| box_corner(lo, hi, i);
        if shaded {
            for (n, q) in BOX_FACES {
                let n = turn(n);
                for k in [q[0], q[1], q[2], q[0], q[2], q[3]] {
                    face(sc, place(corner(k)), n, fill);
                }
            }
        }
        for (a, b) in [(0, 1), (2, 3), (4, 5), (6, 7), (0, 2), (1, 3), (4, 6), (5, 7), (0, 4), (1, 5), (2, 6), (3, 7)] {
            sc.line(place(corner(a)), place(corner(b)), edge, 1.3, false);
        }
    }
}

/// Where a row of `size` goes in `area`: as low, then as far left, as `covers` (what lies over the
/// view) leave free. In the corner when they leave no room.
pub(crate) fn row_spot(area: egui::Rect, covers: &[egui::Rect], size: egui::Vec2) -> egui::Rect {
    const GAP: f32 = 8.0;
    let mut bottoms = vec![area.bottom()];
    bottoms.extend(covers.iter().map(|c| c.top()).filter(|y| *y < area.bottom()));
    bottoms.sort_by(|a, b| b.total_cmp(a));
    let mut lefts = vec![area.left()];
    lefts.extend(covers.iter().map(|c| c.right()).filter(|x| *x > area.left()));
    lefts.sort_by(f32::total_cmp);
    let at = |left: f32, bottom: f32| egui::Rect::from_min_size(egui::pos2(left + GAP, bottom - GAP - size.y), size);
    let free = |r: &egui::Rect| area.contains_rect(*r) && !covers.iter().any(|c| c.intersects(*r));
    bottoms
        .iter()
        .flat_map(|b| lefts.iter().map(move |l| (*l, *b)))
        .map(|(l, b)| at(l, b))
        .find(free)
        .unwrap_or_else(|| at(area.left(), area.bottom()))
}

/// Keep the shown setup's fixtures worked out (on a thread), and draw in the view's corner the eye
/// that shows or hides them, a mark for what to know of their soft jaws and, in words, what of them
/// is not drawn: a fixture whose model
/// couldn't be read, a part drawing, or a placement that failed. An empty view never reads as
/// "no vise". Gives the places it took.
pub(crate) fn show(app: &mut SolveApp, ui: &mut egui::Ui, painter: &egui::Painter) -> Vec<egui::Rect> {
    if crate::manufacture_fixture_library::model_alone(app) {
        return Vec::new();
    }
    let Some(setup) = shown_setup(app).filter(|s| !s.0.workholding.is_empty()) else { return Vec::new() };
    let shown = answer(app, painter.ctx(), setup, library_folder(app, false));
    let tokens = Tokens::get();
    let hidden = drawing().hidden.load(Ordering::Acquire);
    // Clear of the panels, the History bar and the navigation bar that lie over the view: what is
    // not drawn is said here, so it must be where it can be read.
    let mut covers = crate::shell::covered_rects(app);
    covers.extend(app.viewport.layout.as_ref().map(|l| l.navigation));
    let row = row_spot(painter.clip_rect(), &covers, egui::vec2(352.0, tokens.control_height));
    // What the row is for, as the stock's own row has it.
    let icon = egui::Rect::from_center_size(row.left_center() + egui::vec2(12.0, 0.0), egui::vec2(18.0, 18.0));
    crate::icons::paint_icon(painter, icon, "cam_fixture", 1.0);
    let eye = egui::Rect::from_center_size(row.left_center() + egui::vec2(36.0, 0.0), egui::vec2(24.0, 24.0));
    let label = if hidden { tr!("ui.cam.fix_view_show") } else { tr!("ui.cam.fix_view_hide") };
    let ink = hidden.then_some(tokens.text_dim);
    if crate::ui_kit::icon_button_colored(ui, eye, "eye", label, ink).clicked() {
        drawing().hidden.store(!hidden, Ordering::Release);
        ui.ctx().request_repaint();
    }
    if !hidden {
        let mut opacity = opacity(app);
        // As high as the kit draws a control, on one middle line with the eye.
        let up = egui::vec2(8.0, (eye.height() - tokens.control_height) / 2.0);
        let slider = egui::Rect::from_min_size(eye.right_top() + up, egui::vec2(160.0, tokens.control_height));
        let place = egui::UiBuilder::new().id_salt("cam_fix_opacity").max_rect(slider).layout(egui::Layout::left_to_right(egui::Align::Center));
        let look = crate::ui_kit::Slider { step: Some(1.0), format: |v| format!("{v:.0}%"), integer: true, ..Default::default() };
        let moved = ui
            .scope_builder(place, |ui| crate::ui_kit::slider(ui, &mut opacity, LEAST_OPACITY..=100, look))
            .inner
            .backing_on_hover_text(tr!("ui.cam.fix_view_opacity"));
        if moved.changed() {
            app.preferences.cam_fixture_opacity = opacity;
            if opacity < 100 {
                app.preferences.cam_fixture_see_through = opacity;
            }
            ui.ctx().request_repaint();
        }
        // One press between solid and see-through (George 2026-12-09: "see the vise as a solid model").
        let solid = opacity >= 100;
        let button = egui::Rect::from_min_size(slider.right_top() + egui::vec2(8.0, 0.0), egui::vec2(96.0, tokens.control_height));
        let label = if solid { tr!("ui.cam.fix_view_see_through") } else { tr!("ui.cam.fix_view_solid") };
        if crate::ui_kit::button_at(ui, "cam_fix_solid", button, label, crate::ui_kit::Button::Normal)
            .backing_on_hover_text(tr!("ui.cam.fix_view_solid_tip"))
            .clicked()
        {
            let back = app.preferences.cam_fixture_see_through.clamp(LEAST_OPACITY, 99);
            app.preferences.cam_fixture_opacity = if solid { back } else { 100 };
            ui.ctx().request_repaint();
        }
    }
    let (missing, jaws) = match shown.as_deref() {
        _ if hidden => Default::default(),
        Some(Ok(shown)) => (missing(shown), jaw_lines(shown, &app.session.doc)),
        Some(Err(e)) => (vec![format!("{} {e}", tr!("ui.cam.fix_view_failed"))], Vec::new()),
        None => Default::default(),
    };
    // What to know of the soft jaws is behind a mark at the row's end, as the panel's warnings are
    // (George, 2026-12-23: "a pop up you click to see"): its words on hover, the list on a click.
    if !jaws.is_empty() {
        let mark = egui::Rect::from_center_size(egui::pos2(row.right() - 12.0, eye.center().y), eye.size());
        let icon = if jaws.iter().any(|l| l.red) { "warning" } else { "help" };
        let words = jaws.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join("\n");
        crate::scenario::publish_target("cam:fixture-notes", mark);
        if crate::ui_kit::icon_button_colored(ui, mark, icon, &words, None).clicked() {
            crate::manufacture_warnings::open(app, ui.ctx(), crate::manufacture_warnings::Of::Fixtures);
        }
    }
    ui.ctx().data_mut(|d| d.insert_temp(notes_id(), std::sync::Arc::new(jaws)));
    if missing.is_empty() {
        return vec![row];
    }
    // What is not drawn stays in sight, wrapped to the room there is and over a backing of the
    // panel's color: small gray words over the part ran to the window's edge and were missed
    // (Bill, 2026-12-24, at 1366 by 768).
    let font = egui::FontId::proportional(tokens.font_body);
    let galley = painter.layout(missing.join("\n"), font, tokens.text, notes_width(painter.clip_rect(), &covers, row));
    let words = egui::Align2::LEFT_BOTTOM.anchor_size(row.left_top() + egui::vec2(6.0, -6.0), galley.size());
    painter.rect_filled(words.expand2(egui::vec2(6.0, 3.0)), tokens.radius_sm, tokens.panel.gamma_multiply(0.9));
    crate::scenario::publish_target("cam:fixture-missing", words);
    painter.galley(words.min, galley, tokens.text);
    vec![row, words]
}

/// The widest the words over `row` get, in points: a longer line is hard to read.
const NOTES_WIDEST: f32 = 460.0;

/// How wide the words that stand over `row` may be: up to the nearest of `covers` beside them or the
/// view's edge, and never so narrow that they can't be read.
fn notes_width(area: egui::Rect, covers: &[egui::Rect], row: egui::Rect) -> f32 {
    let over = row.top() - 100.0..row.top();
    let beside = covers.iter().filter(|c| c.left() > row.left() && c.top() < over.end && c.bottom() > over.start).map(|c| c.left());
    (beside.fold(area.right(), f32::min) - row.left() - 20.0).clamp(160.0, NOTES_WIDEST)
}

fn notes_id() -> egui::Id {
    egui::Id::unique("sc_cam_fixture_notes")
}

/// What there is to know of the shown setup's soft jaws, as the mark beside the eye has it.
pub(crate) fn noted(ctx: &egui::Context) -> Vec<Line> {
    ctx.data(|d| d.get_temp::<std::sync::Arc<Vec<Line>>>(notes_id())).map(|l| l.to_vec()).unwrap_or_default()
}

/// The lines that say what of `shown` is missing from the drawing, in words.
fn missing(shown: &ShownFixtures) -> Vec<String> {
    let mut out: Vec<String> = shown.unchecked.iter().map(|u| format!("{} {}: {}", tr!("ui.cam.fix_view_not_drawn"), u.fixture, u.reason)).collect();
    if shown.cut_short {
        out.push(tr!("ui.cam.fix_view_part").to_string());
    }
    out
}

/// What `shown`'s soft jaws have to say; red is what the person must act on.
fn jaw_lines(shown: &ShownFixtures, doc: &Document) -> Vec<Line> {
    manufacture_soft_jaws::lines(&shown.soft_jaws, doc).iter().zip(&shown.soft_jaws).map(|(words, f)| Line::words(words, f.is_red())).collect()
}

#[cfg(test)]
#[path = "manufacture_fixture_view_tests.rs"]
pub(crate) mod tests;
