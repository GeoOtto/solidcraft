//! Compare Revs: an old and a new revision of a part side by side, turning together, with what
//! changed colored on both and listed under them (George, 2026-12-25: "old and new side by side").
//!
//! The answer comes from `solidcraft_engine::cmd::rev_compare`, worked out beside the window on
//! the two bodies' exact faces. Here it is only drawn: the left view shows the old body, the
//! right one the new, a changed feature amber, a new one green, one that is gone red (its place
//! see-through on the new side). A row's number stands on its feature in both views; pointing at
//! a row lights its faces. A new revision that came in somewhere else is moved onto the old one
//! first, as one step that Undo takes back.

use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use cad_geom::rev_match::{FaceMatch, State};
use cad_geom::rev_place::Placing;
use cad_geom::rigid::Rigid3;
use egui::{Color32, Rect};
use serde_json::json;
use solidcraft_engine::Sel;
use solidcraft_engine::cmd::rev_compare::{RevCompared, RevSide, compare_rev_bodies, rows_of};
use solidcraft_engine::doc::ModelState;
use solidcraft_engine::doc::appearance::Look;
use solidcraft_engine::doc::display_units::format_length;
use solidcraft_engine::geom::{Mesh, MeshGeom as _, Vec3Geom as _};
use solidcraft_engine::schema::rev_compare::{RevAlso, RevChange, RevKind, RevPart, RevWhat};
use solidcraft_kernel::api::record::Vec3;
use solidcraft_viewport::Camera;

use crate::ui_kit::BackingTooltipExt as _;
use crate::viewport::Proj;
use crate::{SolveApp, ui_kit};

/// The ribbon command this file answers.
pub const COMPARE_REVS: &str = "inspect.compare_revs";
/// Decimal places sizes are shown to, in the shop's unit.
const PLACES: u8 = 4;
/// A part of a move smaller than this is not named (mm, .0001 in).
const NAMED: f64 = 0.002_54;
/// How see-through a feature that is gone is drawn on the new side (of 255).
const GHOST: u8 = 90;
/// How much of the free room above the card the two bodies fill.
const FILLS: f64 = 0.92;
/// The lines of the list shown before it scrolls: a half one says that there is more.
const LIST_ROWS: f32 = 3.5;
/// The radius of a tag's ring.
const TAG: f32 = 9.0;

/// What a change is colored as.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Tone {
    Changed,
    New,
    Gone,
}

impl Tone {
    fn of(what: &RevWhat) -> Self {
        match what {
            RevWhat::New => Self::New,
            RevWhat::Gone => Self::Gone,
            _ => Self::Changed,
        }
    }

    fn color(self) -> Color32 {
        let t = solidcraft_theme::Tokens::get();
        match self {
            Self::Changed => t.warning,
            Self::New => t.agent_ok,
            Self::Gone => t.error,
        }
    }
}

/// How far the comparison is.
enum Answer {
    /// Nothing to compare yet.
    None,
    Found(Box<RevCompared>),
    Failed(String),
    /// Stopped by the person.
    Stopped,
}

/// What a comparison was made of: the bodies' names, and their shapes.
struct Read {
    names: [String; 2],
    shapes: [Arc<Mesh>; 2],
}

impl Read {
    fn same(&self, other: &Self) -> bool {
        self.names == other.names && self.shapes.iter().zip(&other.shapes).all(|(a, b)| Arc::ptr_eq(a, b))
    }
}

type Reply = Result<Option<RevCompared>, RevSide>;

/// A comparison running beside the window. Closing the card, or another pick, stops it.
struct Job {
    reply: std::sync::mpsc::Receiver<Reply>,
    stop: Arc<AtomicBool>,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// What the card lights on the model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Lit {
    /// The faces of a row.
    Row(usize),
    /// The faces the two were lined up on.
    Same,
}

/// The open card.
struct Card {
    document: String,
    /// Its place among the open designs, and how many there were.
    tab: (usize, usize),
    /// The old and the new body picked, by name.
    picks: [Option<String>; 2],
    read: Option<Read>,
    /// The two last compared, by name.
    pair: [String; 2],
    job: Option<Job>,
    /// The bodies there were when a file was picked to come in: the one that then is new is the new rev.
    coming: Option<Vec<String>>,
    answer: Answer,
    /// The new body was moved onto the old one already: not done by itself again, so Undo holds.
    moved: bool,
    /// A setup uses the new body, so it was not moved.
    used: bool,
    /// What stays lit.
    lit: Option<Lit>,
    hovered: Option<Lit>,
    /// The view opened beside the shown one for this, closed with the card.
    opened: Option<u64>,
    /// How the two views were framed.
    framed: Framed,
}

/// Where the two views stand in the window, and the card under them.
type Places = ([Rect; 2], Rect);

/// Framing the two bodies: once the views and the card have settled, and again when they change
/// while nobody has turned the bodies since.
#[derive(Default)]
struct Framed {
    /// The places of the last frame.
    seen: Option<Places>,
    /// The places it was framed for, and the camera that gave.
    done: Option<(Places, Camera)>,
    /// The camera both views had in the last frame.
    camera: Option<Camera>,
}

/// A row's number and where it stands on the old and the new body: the two ends of a hole, of
/// which the one nearer the eye is taken, else one place twice.
struct Tag {
    number: usize,
    at: [[Vec3; 2]; 2],
    tone: Tone,
}

/// What the two views draw.
pub(crate) struct Shown {
    document: String,
    views: [u64; 2],
    names: [String; 2],
    /// What they are called over the views.
    labels: Vec<String>,
    looks: [HashMap<usize, Tone>; 2],
    tags: Vec<Tag>,
    /// The triangles of what is gone, where the new body lies.
    ghost: Vec<[Vec3; 3]>,
    key: u64,
}

thread_local! {
    static CARD: RefCell<Option<Card>> = const { RefCell::new(None) };
    /// The frames left until the one view a closed card leaves is framed: it is laid out first.
    static LEAVING: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
    static SHOWN: RefCell<Option<Rc<Shown>>> = const { RefCell::new(None) };
}

/// Whether `id` is this file's command.
pub fn handles(id: &str) -> bool {
    id == COMPARE_REVS
}

/// Whether the card is open on the open design.
pub fn open(app: &SolveApp) -> bool {
    CARD.with_borrow(|c| c.as_ref().is_some_and(|k| k.document == app.session.document_id))
}

/// A ribbon click: open the card on the likely two bodies, or close it.
pub fn start(app: &mut SolveApp) {
    if open(app) {
        if let Some(card) = CARD.take() {
            close(app, card);
        }
        return;
    }
    // One left open on another design goes with its views' colors.
    SHOWN.set(None);
    let names = bodies(app);
    let mut picks = first_picks(&app.session.selection, &names);
    picks.iter_mut().for_each(|p| *p = p.take().filter(|p| names.contains(p)));
    let card = Card {
        document: app.session.document_id.clone(),
        tab: (app.docs.active, app.docs.count()),
        picks,
        read: None,
        pair: Default::default(),
        job: None,
        coming: None,
        answer: Answer::None,
        moved: false,
        used: false,
        lit: None,
        hovered: None,
        opened: None,
        framed: Framed::default(),
    };
    CARD.set(Some(card));
}

fn close(app: &mut SolveApp, card: Card) {
    SHOWN.set(None);
    if let Some(view) = card.opened {
        crate::documents::view_layout(app, solidcraft_views::Preset::Single);
        crate::documents::view_close(app, view);
        LEAVING.set(2);
    }
}

/// The bodies with exact faces, in the design's order: none of the setups' fixtures and stock.
fn bodies(app: &SolveApp) -> Vec<String> {
    let fixtures = solidcraft_engine::cmd::manufacture_fixture_piece::fixture_piece_bodies(&app.session);
    let mut names = exact_bodies(&crate::open_meshing::shown_world(app));
    names.retain(|b| !fixtures.contains(b));
    names
}

fn exact_bodies(world: &ModelState) -> Vec<String> {
    world.bodies.iter().filter(|b| !b.body.is_mesh()).map(|b| b.name.clone()).collect()
}

/// What the bodies are called here: one that came in as a file of its own has the file's name
/// (the body in it is often called the same on every rev), else its own.
fn labels(app: &SolveApp, names: &[String]) -> Vec<String> {
    let (world, doc) = (crate::open_meshing::shown_world(app), &app.session.doc);
    let homes: HashMap<&str, u64> = world.bodies.iter().map(|b| (b.name.as_str(), doc.model_body_component(b))).collect();
    let label = |name: &String| {
        let home = homes.get(name.as_str()).filter(|id| **id != 0)?;
        let part = &doc.components.iter().find(|c| c.id == *home)?.name;
        let alone = homes.values().filter(|id| *id == home).count() == 1;
        Some(if alone { part.clone() } else { format!("{part}: {name}") })
    };
    names.iter().map(|n| label(n).unwrap_or_else(|| n.clone())).collect()
}

/// The old and the new body to start on: the two picked ones, else the design's only two. With
/// more, which one is the new rev is the person's to say.
fn first_picks(picked: &[Sel], names: &[String]) -> [Option<String>; 2] {
    let mut of: Vec<&String> = Vec::new();
    for s in picked {
        if let Sel::Body { name: body, .. } | Sel::Face { body, .. } | Sel::Edge { body, .. } = s
            && !of.contains(&body)
        {
            of.push(body);
        }
    }
    if let [a, b] = of.as_slice() {
        return [Some((*a).clone()), Some((*b).clone())];
    }
    match (names, of.as_slice()) {
        ([a, b], _) => [Some(a.clone()), Some(b.clone())],
        (_, [a]) => [Some((*a).clone()), None],
        _ => [names.first().cloned(), None],
    }
}

/// Pick the new rev's file and bring it in beside the old one; the ribbon stays where it is.
fn bring_in(app: &mut SolveApp) {
    app.pick_open_for(&["step", "stp"], |app, path| {
        let Some(path) = path else { return };
        let there = exact_bodies(&crate::open_meshing::session_world(&app.session));
        CARD.with_borrow_mut(|c| {
            if let Some(card) = c.as_mut().filter(|k| k.document == app.session.document_id) {
                card.coming = Some(there);
            }
        });
        app.insert_path_async(&path);
    });
}

/// The body that came in with the picked file is the new rev. Of several, the person says which.
/// Settled once the file is in, or was given up: a body made later is none of it.
fn came_in(app: &SolveApp, card: &mut Card) {
    let asked = app.import_options.is_some() || !app.import_options_waiting.is_empty();
    if card.coming.is_none() || asked || !app.file_load.idle() {
        return;
    }
    let there = card.coming.take().unwrap_or_default();
    let world = crate::open_meshing::session_world(&app.session);
    let mut new: Vec<String> = exact_bodies(&world).into_iter().filter(|n| !there.contains(n)).collect();
    if let Some(name) = new.pop() {
        card.picks[1] = new.is_empty().then_some(name);
    }
}

/// Start a comparison when the two bodies, or their shapes, are others than the last one's.
fn refresh(app: &SolveApp, card: &mut Card) {
    let world = crate::open_meshing::shown_world(app);
    let of = |name: &Option<String>| world.body(name.as_ref()?);
    let ([Some(old), Some(new)], true) = ([of(&card.picks[0]), of(&card.picks[1])], card.picks[0] != card.picks[1]) else {
        if card.read.take().is_some() {
            (card.job, card.answer, card.lit) = (None, Answer::None, None);
            SHOWN.set(None);
        }
        return;
    };
    let now = Read { names: [old.name.clone(), new.name.clone()], shapes: [old.mesh(), new.mesh()] };
    if card.read.as_ref().is_some_and(|r| r.same(&now)) {
        return;
    }
    if card.pair != now.names {
        // Another two: the new one is lined up by itself again.
        (card.moved, card.used) = (false, false);
        card.pair.clone_from(&now.names);
    }
    card.read = Some(now);
    (card.answer, card.lit) = (Answer::None, None);
    SHOWN.set(None);
    let stop = Arc::new(AtomicBool::new(false));
    let (tx, reply) = std::sync::mpsc::channel();
    let (a, b) = (old.body.clone(), new.body.clone());
    let told = stop.clone();
    let work = move || {
        let _ = tx.send(compare_rev_bodies(&a, &b, &|| told.load(Ordering::Relaxed)));
    };
    card.job = Some(Job { reply, stop });
    #[cfg(target_arch = "wasm32")]
    work();
    #[cfg(not(target_arch = "wasm32"))]
    if std::thread::Builder::new().name("compare revs".into()).spawn(work).is_err() {
        (card.job, card.answer) = (None, Answer::Failed(tr!("ui.rev_compare.failed").to_string()));
    }
}

/// Take the running comparison's answer when it has come (`wait`: wait for it).
fn poll(app: &mut SolveApp, card: &mut Card, wait: bool) {
    use std::sync::mpsc::TryRecvError;
    let Some(job) = &card.job else { return };
    let got = if wait { job.reply.recv().map_err(|_| TryRecvError::Disconnected) } else { job.reply.try_recv() };
    let reply = match got {
        Err(TryRecvError::Empty) => return,
        Err(TryRecvError::Disconnected) => None,
        Ok(reply) => Some(reply),
    };
    card.job = None;
    card.answer = match reply {
        Some(Ok(Some(found))) => Answer::Found(Box::new(found)),
        Some(Err(side)) => {
            let name = card.picks[usize::from(side == RevSide::New)].clone().unwrap_or_default();
            Answer::Failed(tr!("ui.rev_compare.is_mesh", name = &name).to_string())
        }
        Some(Ok(None)) | None => Answer::Failed(tr!("ui.rev_compare.failed").to_string()),
    };
    arrived(app, card);
}

/// Whether a setup of the design uses the body `name`, or the component it is in: as its part, its
/// stock, a fixture or a jaw, or by a pick on it.
fn in_a_setup(app: &SolveApp, name: &str) -> bool {
    let doc = &app.session.doc;
    let world = crate::open_meshing::shown_world(app);
    let home = world.body(name).map(|b| doc.model_body_component(b)).filter(|id| *id != 0);
    let pieces = doc.manufacture.setups.iter().flat_map(|s| &s.workholding).flat_map(|u| u.piece.iter().chain(&u.jaws));
    if pieces.into_iter().any(|p| Some(p.component) == home) {
        return true;
    }
    let mut left = vec![serde_json::to_value(&doc.manufacture.setups).unwrap_or_default()];
    while let Some(v) = left.pop() {
        match v {
            serde_json::Value::String(s) if s.strip_prefix(name).is_some_and(|rest| rest.is_empty() || rest.starts_with("::")) => return true,
            serde_json::Value::Array(a) => left.extend(a),
            serde_json::Value::Object(o) => left.extend(o.into_iter().map(|(_, v)| v)),
            _ => {}
        }
    }
    false
}

/// An answer came: bring the new body onto the old one when it lies elsewhere, else show it. One a
/// setup uses stays where it is until a person presses the fit.
fn arrived(app: &mut SolveApp, card: &mut Card) {
    let Answer::Found(found) = &card.answer else { return };
    if place(found).is_none() && found.placings.first().is_some_and(|p| p.lined_up()) && !card.moved {
        card.moved = true;
        card.used = card.picks[1].as_ref().is_some_and(|new| in_a_setup(app, new));
        if !card.used && bring(app, card, 0) {
            return;
        }
    }
    show_two(app, card);
}

/// The fit that has the new body where it lies now.
fn place(found: &RevCompared) -> Option<usize> {
    found.placings.iter().position(|p| p.motion == Rigid3::IDENTITY && p.lined_up())
}

/// Move the new body so that it lies on the old one as fit `n` has it. Whether it was moved.
fn bring(app: &mut SolveApp, card: &Card, n: usize) -> bool {
    let Answer::Found(found) = &card.answer else { return false };
    let (Some(p), Some(new)) = (found.placings.get(n), &card.picks[1]) else { return false };
    let m = p.motion.inverse();
    let row = |a: f64, b: f64, c: f64, d: f64| json!([a, b, c, d]);
    let matrix = json!([row(m.x.x, m.y.x, m.z.x, m.shift.x), row(m.x.y, m.y.y, m.z.y, m.shift.y), row(m.x.z, m.y.z, m.z.z, m.shift.z)]);
    match app.run("solid.move", json!({"bodies": [new], "matrix": matrix})) {
        Ok(_) => {
            let name = labels(app, std::slice::from_ref(new)).pop().unwrap_or_default();
            app.set_status(tr!("ui.rev_compare.moved", name = &name).to_string(), false);
            true
        }
        Err(e) => {
            app.set_status(e, true);
            false
        }
    }
}

fn hue(color: Color32) -> Look {
    Look::custom([color.r(), color.g(), color.b()], 1.0)
}

fn vec3(p: [f64; 3]) -> Vec3 {
    Vec3::new(p[0], p[1], p[2])
}

/// Where a feature's number may stand: the middle of either end of a hole, else its own middle.
fn ends(mesh: &Mesh, part: &RevPart) -> [Vec3; 2] {
    let mid = vec3(part.at);
    let faces: std::collections::HashSet<usize> = part.faces.iter().copied().collect();
    let corners = |t: &[u32; 3]| t.map(|k| mesh.positions.get(k as usize).copied().unwrap_or_default());
    let tris: Vec<[Vec3; 3]> =
        mesh.triangles.iter().zip(&mesh.tri_face).filter(|(_, f)| faces.contains(&(**f as usize))).map(|(t, _)| corners(t)).collect();
    let normals: Vec<Vec3> = tris.iter().filter_map(|t| (t[1] - t[0]).cross(t[2] - t[0]).normalized()).collect();
    let (RevKind::Hole { .. }, Some(first)) = (&part.kind, normals.first()) else { return [mid; 2] };
    // The way a hole runs is square to every bit of its wall.
    let axis = normals.iter().map(|n| first.cross(*n)).max_by(|a, b| a.length().total_cmp(&b.length())).and_then(|a| a.normalized());
    let Some(axis) = axis.filter(|a| normals.iter().all(|n| n.dot(*a).abs() < 0.01)) else { return [mid; 2] };
    let along = tris.iter().flatten().map(|p| (*p - mid).dot(axis));
    let (lo, hi) = along.fold((0.0_f64, 0.0_f64), |(lo, hi), d| (lo.min(d), hi.max(d)));
    [mid + axis * lo, mid + axis * hi]
}

/// Put the old and the new body in two views side by side that turn together, with what changed
/// colored on them.
fn show_two(app: &mut SolveApp, card: &mut Card) {
    let (Answer::Found(found), Some(read)) = (&card.answer, &card.read) else { return };
    let before = crate::documents::visible_view_ids(app);
    let Some(views) = crate::documents::two_views(app) else { return };
    card.opened = card.opened.or_else(|| views.into_iter().find(|v| !before.contains(v)).filter(|_| before.len() == 1));
    let n = place(found).unwrap_or(0);
    let rows = rows_of(found, n);
    let mut looks = [HashMap::new(), HashMap::new()];
    let mut tags = Vec::new();
    let (to_new, to_old) = found.placings.get(n).map_or((Rigid3::IDENTITY, Rigid3::IDENTITY), |p| (p.motion, p.motion.inverse()));
    let mut gone = std::collections::HashSet::new();
    for (i, r) in rows.iter().enumerate() {
        let tone = Tone::of(&r.what);
        for (look, part) in looks.iter_mut().zip([&r.old, &r.new]) {
            look.extend(part.iter().flat_map(|p| &p.faces).map(|f| (*f, tone)));
        }
        if tone == Tone::Gone {
            gone.extend(r.old.iter().flat_map(|p| &p.faces).copied());
        }
        let at = match (r.old.as_ref().map(|p| ends(&read.shapes[0], p)), r.new.as_ref().map(|p| ends(&read.shapes[1], p))) {
            (Some(a), Some(b)) => [a, b],
            (Some(a), None) => [a, a.map(|p| to_new.point(p))],
            (None, Some(b)) => [b.map(|p| to_old.point(p)), b],
            (None, None) => continue,
        };
        tags.push(Tag { number: i + 1, at, tone });
    }
    let mesh = &read.shapes[0];
    let ghost = mesh
        .triangles
        .iter()
        .zip(&mesh.tri_face)
        .filter(|(_, f)| gone.contains(&(**f as usize)))
        .map(|(t, _)| t.map(|k| to_new.point(mesh.positions.get(k as usize).copied().unwrap_or_default())))
        .collect();
    let mut h = std::collections::hash_map::DefaultHasher::new();
    read.shapes.iter().for_each(|s| Arc::as_ptr(s).hash(&mut h));
    (views, &read.names, n, rows.len()).hash(&mut h);
    let shown = Shown {
        document: card.document.clone(),
        views,
        names: read.names.clone(),
        labels: labels(app, &read.names),
        looks,
        tags,
        ghost,
        key: h.finish() | 1,
    };
    SHOWN.set(Some(Rc::new(shown)));
    card.framed.done = None;
}

/// How far the new body stands from the old one while it is not on it: each view looks at its own.
fn apart(card: &Card) -> Vec3 {
    match (&card.answer, &card.read) {
        (Answer::Found(found), Some(read)) if place(found).is_none() => {
            let [old, new] = [0, 1].map(|n| read.shapes[n].bounds());
            (new.min + new.max - old.min - old.max) * 0.5
        }
        _ => Vec3::ZERO,
    }
}

/// Keep one camera in both views, moving with whichever was moved, and frame the two bodies in
/// the room above the card. It is kept as the old one's view has it.
fn frame_two(app: &mut SolveApp, ctx: &egui::Context, card: &mut Card) {
    let Some(shown) = SHOWN.with_borrow(Clone::clone) else { return };
    let ids = shown.views;
    let ([Some(a), Some(b)], Some(read)) = (ids.map(|id| crate::documents::visible_camera(app, id)), &card.read) else { return };
    let apart = apart(card);
    let seen_by = |c: Camera, by: Vec3| Camera { target: c.target + by, ..c };
    let mut b = seen_by(b, apart * -1.0);
    let first = ids[0] == app.docs.views.active().id;
    // A turn or a zoom reaches the other view by the camera link already; a pan is the moved one's alone.
    let last = card.framed.camera;
    let moved = |c: &Camera| last.is_some_and(|last| (last.target - c.target).length() > 1e-9 * (1.0 + c.target.length() + apart.length()));
    if let Some(last) = last.filter(|_| !moved(&b)) {
        // There and back rounds.
        b.target = last.target;
    }
    let from = match (moved(&a), moved(&b)) {
        (true, false) => a,
        (false, true) => b,
        _ if first => a,
        _ => b,
    };
    let both = |c: Camera| [(ids[0], c), (ids[1], seen_by(c, apart))];
    crate::documents::set_cameras(app, both(from));
    card.framed.camera = Some(from);
    let place =
        |id: u64| if id == app.docs.views.active().id { app.viewport.rect } else { app.viewport.cards.iter().find(|c| c.0 == id).map(|c| c.1) };
    let ([Some(left), Some(right)], Some(under)) = (ids.map(place), ctx.memory(|m| m.area_rect(window_id()))) else { return };
    let places = ([left, right], under);
    if card.framed.seen.replace(places) != Some(places) {
        ctx.request_repaint();
        return;
    }
    if card.framed.done.is_some_and(|(at, camera)| at == places || camera != from) {
        return;
    }
    let mut covers = crate::shell::covered_rects(app);
    covers.push(under);
    let mut there = read.shapes[1].bounds();
    (there.min, there.max) = (there.min - apart, there.max - apart);
    let bounds = read.shapes[0].bounds().union(&there);
    let to = crate::viewport_layout::shared_room(places.0, &covers)
        .and_then(|room| {
            crate::viewport_layout::fit_bounds_sized(from, &bounds, &room, app.view_fov(), FILLS * f64::from(app.preferences.home_fit_size))
        })
        .unwrap_or(from);
    crate::documents::set_cameras(app, both(to));
    card.framed.camera = Some(to);
    card.framed.done = Some((places, to));
    ctx.request_repaint();
}

fn window_id() -> egui::Id {
    egui::Id::unique("sc_rev_compare")
}

/// What the view being drawn shows of a comparison: the two sides, and which one this view is.
pub(crate) fn side(app: &SolveApp) -> Option<(Rc<Shown>, usize)> {
    SHOWN.with_borrow(|s| {
        let s = s.as_ref().filter(|s| s.document == app.session.document_id)?;
        let view = app.viewport.compass_view.unwrap_or_else(|| app.docs.views.active().id);
        s.views.iter().position(|v| *v == view).map(|n| (s.clone(), n))
    })
}

/// Whether the view being drawn shows the body `name`, when a comparison has a say in it.
pub(crate) fn draws(app: &SolveApp, name: &str) -> Option<bool> {
    side(app).map(|(s, n)| s.names[n] == name)
}

/// The two compared bodies: each keeps its colors ready though a view shows only one.
pub(crate) fn compared(app: &SolveApp, name: &str) -> bool {
    side(app).is_some_and(|(s, _)| s.names.iter().any(|n| n == name))
}

/// What the scene of the view being drawn is keyed by; 0 without a comparison in it.
pub(crate) fn scene_key(app: &SolveApp) -> u64 {
    side(app).map_or(0, |(s, n)| s.key.wrapping_add(n as u64 * 2))
}

/// The colored faces of `name` in the view being drawn; its other faces are in the plain body
/// color, whatever the part's own colors are.
pub(crate) fn face_looks(app: &SolveApp, name: &str) -> Option<HashMap<usize, Look>> {
    let (s, n) = side(app)?;
    (s.names[n] == name).then(|| s.looks[n].iter().map(|(f, tone)| (*f, hue(tone.color()))).collect())
}

/// The place of what is gone, see-through red on the new side.
pub(crate) fn add_to_scene(app: &SolveApp, sc: &mut crate::gpu::GpuScene) {
    let Some((s, 1)) = side(app) else { return };
    let mut c = crate::viewport::c4(Tone::Gone.color());
    c[3] = GHOST;
    let c = sc.color(c);
    for t in &s.ghost {
        let n = (t[1] - t[0]).cross(t[2] - t[0]).normalized().unwrap_or(Vec3::Z).to_f32();
        for p in t {
            sc.skin_tri(p.to_f32(), n, c);
        }
    }
}

/// The view's name, and the rows' numbers on the part.
pub(crate) fn paint(app: &SolveApp, ui: &mut egui::Ui, painter: &egui::Painter, proj: &Proj) {
    let Some((s, n)) = side(app) else { return };
    let name = s.labels.get(n).unwrap_or(&s.names[n]);
    let label = if n == 0 { tr!("ui.rev_compare.old_view", name = name) } else { tr!("ui.rev_compare.new_view", name = name) };
    let mut bounds = proj.rect;
    if let Some(right) = crate::shell::left_panels(app).iter().map(|r| r.right()).reduce(f32::max) {
        bounds.min.x = bounds.min.x.max(right).min(bounds.max.x);
    }
    let t = solidcraft_theme::Tokens::get();
    let painter = painter.with_clip_rect(painter.clip_rect().intersect(proj.rect));
    let (mut taken, mut crowded): (Vec<egui::Pos2>, bool) = (Vec::new(), false);
    let (.., toward) = proj.cam.basis();
    // The row pointed at or clicked has its number first where they crowd.
    let picked =
        CARD.with_borrow(|c| c.as_ref().and_then(|k| k.hovered.or(k.lit)).and_then(|l| if let Lit::Row(i) = l { Some(i + 1) } else { None }));
    let (first, rest): (Vec<&Tag>, Vec<&Tag>) = s.tags.iter().partition(|t| Some(t.number) == picked);
    for tag in first.into_iter().chain(rest) {
        let [a, b] = tag.at[n];
        let near = if (b - a).dot(toward) > 0.0 { b } else { a };
        let Some(p) = proj.to_screen(near).filter(|p| proj.rect.contains(*p)) else { continue };
        let Some(at) = tag_spot(p, &taken, proj.rect) else {
            crowded = true;
            continue;
        };
        taken.push(at);
        painter.circle(at, TAG, t.panel, egui::Stroke::new(1.5, tag.tone.color()));
        painter.text(at, egui::Align2::CENTER_CENTER, tag.number.to_string(), egui::FontId::proportional(t.font_small), t.text);
    }
    let label = if crowded { tr!("ui.rev_compare.numbers_left_off", view = &label).to_string() } else { label.to_string() };
    ui_kit::comparison_badge(ui, bounds, &label, false);
}

/// Where a number for `at` goes in the view `rect`: there, else at the first free place beside it.
/// `None` where neither is free: the face keeps its color, and zooming in makes room.
fn tag_spot(at: egui::Pos2, taken: &[egui::Pos2], rect: Rect) -> Option<egui::Pos2> {
    const BESIDE: [[f32; 2]; 9] = [[0.0, 0.0], [1.0, 0.0], [-1.0, 0.0], [0.0, 1.0], [0.0, -1.0], [1.0, 1.0], [-1.0, 1.0], [1.0, -1.0], [-1.0, -1.0]];
    let inside = rect.shrink(TAG);
    if !rect.contains(at) || !inside.is_positive() {
        return None;
    }
    let step = 2.0 * TAG;
    let at = inside.clamp(at);
    let free = |p: &egui::Pos2| inside.contains(*p) && taken.iter().all(|q| q.distance(*p) >= step - 0.01);
    BESIDE.iter().map(|[x, y]| at + egui::vec2(x * step, y * step)).find(free)
}

/// Where the card stands while it is open, for what keeps clear of it.
pub(crate) fn card_rect(app: &SolveApp, ctx: &egui::Context) -> Option<Rect> {
    open(app).then(|| ctx.memory(|m| m.area_rect(window_id()))).flatten()
}

/// The faces lit on the model: the lit row's, else the hovered row's.
pub(crate) fn highlighted(app: &SolveApp) -> Vec<Sel> {
    CARD.with_borrow(|c| {
        let Some(card) = c.as_ref().filter(|k| k.document == app.session.document_id) else { return Vec::new() };
        let (Some(lit), Answer::Found(found), Some(read)) = (card.hovered.or(card.lit), &card.answer, &card.read) else { return Vec::new() };
        let n = place(found).unwrap_or(0);
        let parts = match lit {
            Lit::Row(i) => rows_of(found, n).get(i).map(|r| [r.old.clone(), r.new.clone()]).unwrap_or_default(),
            Lit::Same => found.placings.get(n).map(|p| [&p.matches.old, &p.matches.new].map(|m| same_faces(m))).unwrap_or_default(),
        };
        read.names.iter().zip(&parts).flat_map(|(body, part)| lit_faces(body, part.as_ref())).collect()
    })
}

/// The faces that are the same on both.
fn same_faces(matches: &[FaceMatch]) -> Option<RevPart> {
    let faces = matches.iter().enumerate().filter(|(_, m)| m.state == State::Same).map(|(i, _)| i).collect();
    Some(RevPart { kind: RevKind::Surface, faces, at: [0.0; 3] })
}

fn lit_faces(body: &str, part: Option<&RevPart>) -> Vec<Sel> {
    part.into_iter().flat_map(|p| p.faces.iter().map(|f| Sel::Face { body: body.to_string(), index: *f, point: vec3(p.at) })).collect()
}

/// Whether the card lights anything now.
pub(crate) fn lights(app: &SolveApp) -> bool {
    CARD.with_borrow(|c| c.as_ref().is_some_and(|k| k.document == app.session.document_id && k.hovered.or(k.lit).is_some()))
}

/// Draw the card when it is open. Called once per frame.
pub fn show(app: &mut SolveApp, ctx: &egui::Context) {
    if LEAVING.get() > 0 {
        LEAVING.set(LEAVING.get() - 1);
        if LEAVING.get() == 0 {
            app.fit_view();
        }
        ctx.request_repaint();
    }
    let Some(mut card) = CARD.take() else { return };
    if card.document != app.session.document_id {
        if app.docs.holds(&card.document) {
            CARD.set(Some(card));
        } else if card.tab == (app.docs.active, app.docs.count()) {
            // Another design was opened in its place: that one gets its single view back.
            close(app, card);
        } else {
            SHOWN.set(None);
        }
        return;
    }
    poll(app, &mut card, false);
    came_in(app, &mut card);
    refresh(app, &mut card);
    let keep = crate::manufacture_window::in_shop_unit(app, |app| draw(app, ctx, &mut card));
    if keep {
        frame_two(app, ctx, &mut card);
        CARD.set(Some(card));
    } else {
        close(app, card);
    }
}

/// What a press in the card asks for, done once the card is drawn.
enum Ask {
    BringIn,
    Fit(usize),
}

/// The card; `false` once it is closed.
fn draw(app: &mut SolveApp, ctx: &egui::Context, card: &mut Card) -> bool {
    if card.job.is_some() {
        ctx.request_repaint_after(std::time::Duration::from_millis(50));
    }
    let unit = crate::length_input::unit(&app.session.doc).to_string();
    let len = |mm: f64| format_length(mm, &unit, PLACES);
    let names = bodies(app);
    let labels = labels(app, &names);
    let t = solidcraft_theme::Tokens::get();
    let title = tr!("cmd.inspect.compare_revs").to_string();
    let screen = ctx.content_rect();
    let mut area = crate::shell::bottom_readout_rect(app, app.shell.content.unwrap_or(screen));
    if let Some(right) = crate::shell::left_panels(app).iter().map(|r| r.right()).reduce(f32::max) {
        area.min.x = right.clamp(area.left(), area.center().x);
    }
    let mut ask = None;
    let mut hovered = None;
    let (closed, action) = ui_kit::Window::new(window_id(), "compare", &title)
        .label_icons(crate::manufacture_label_icons::for_label)
        .anchor(egui::Align2::CENTER_BOTTOM, area.center_bottom() - screen.center_bottom())
        .cards((area.width() / t.form_card_width).min(3.0))
        .actions("", "", None)
        .show(ctx, true, |ui| {
            ui.horizontal(|ui| {
                for (pick, (id, label)) in
                    card.picks.iter_mut().zip([("sc_rev_compare_old", tr!("ui.rev_compare.old")), ("sc_rev_compare_new", tr!("ui.rev_compare.new"))])
                {
                    ui_kit::text(ui, label, ui_kit::Text::Inline);
                    let current = names.iter().position(|n| Some(n) == pick.as_ref()).and_then(|n| labels.get(n)).cloned().unwrap_or_default();
                    ui_kit::bounded_dropdown_menu(ui, id, &current, t.form_card_width * 0.5, |ui| {
                        for (name, label) in names.iter().zip(&labels) {
                            if ui_kit::list_picker(ui, &format!("{id}:{name}"), label, pick.as_ref() == Some(name)).clicked() {
                                *pick = Some(name.clone());
                                card.coming = None;
                                ui.close();
                            }
                        }
                    });
                }
                if ui_kit::icon_label_button(ui, tr!("ui.rev_compare.bring_in"), "import", true, false)
                    .backing_on_hover_text(tr!("ui.rev_compare.bring_in_tip"))
                    .clicked()
                {
                    ask = Some(Ask::BringIn);
                }
            });
            if card.job.is_some() {
                ui.horizontal(|ui| {
                    ui_kit::text(ui, tr!("ui.rev_compare.comparing"), ui_kit::Text::Inline);
                    if ui_kit::button(ui, tr!("manufacture.output.stop"), ui_kit::Button::Small).clicked() {
                        (card.job, card.answer) = (None, Answer::Stopped);
                    }
                });
                return;
            }
            match &card.answer {
                Answer::None => {
                    ui_kit::text(ui, tr!("ui.rev_compare.pick_two"), ui_kit::Text::Note("rev_compare_pick"));
                }
                Answer::Failed(e) => {
                    ui_kit::text(ui, e, ui_kit::Text::Error("rev_compare_error"));
                }
                Answer::Stopped => {
                    ui.horizontal(|ui| {
                        ui_kit::text(ui, tr!("ui.rev_compare.stopped"), ui_kit::Text::Inline);
                        if ui_kit::button(ui, tr!("ui.rev_compare.again"), ui_kit::Button::Small).clicked() {
                            card.read = None;
                        }
                    });
                }
                Answer::Found(found) => answer(ui, found, card.used, &mut card.lit, &mut hovered, &mut ask, &len),
            }
        });
    card.hovered = hovered;
    match ask {
        Some(Ask::BringIn) => bring_in(app),
        Some(Ask::Fit(n)) => {
            bring(app, card, n);
        }
        None => {}
    }
    !(closed || action == ui_kit::Action::Cancel)
}

/// The answer: how well the two lie on each other, a row for each change, and what was not
/// compared.
fn answer(
    ui: &mut egui::Ui,
    found: &RevCompared,
    used: bool,
    lit: &mut Option<Lit>,
    hovered: &mut Option<Lit>,
    ask: &mut Option<Ask>,
    len: &dyn Fn(f64) -> String,
) {
    let here = place(found);
    let n = here.unwrap_or(0);
    let Some(p) = found.placings.get(n) else { return };
    if !p.lined_up() {
        ui_kit::text(ui, tr!("ui.rev_compare.not_lined_up"), ui_kit::Text::Report("rev_compare_not_lined_up", true));
        return;
    }
    if p.fit.loose() {
        ui_kit::text(ui, tr!("ui.rev_compare.loose"), ui_kit::Text::Report("rev_compare_loose", true));
    }
    let rows = rows_of(found, n);
    if !rows.is_empty() {
        ui_kit::text(ui, &tr!("ui.rev_compare.count", count = &rows.len().to_string()), ui_kit::Text::Note("rev_compare_count"));
        list(ui, &rows, lit, hovered, len);
    } else {
        match found.volume {
            Some(_) => ui_kit::text(ui, tr!("ui.rev_compare.volume_differs"), ui_kit::Text::Error("rev_compare_volume")),
            None => ui_kit::text(ui, tr!("ui.rev_compare.no_change"), ui_kit::Text::SuccessReport("rev_compare_none")),
        };
    }
    if found.placings.iter().filter(|p| p.lined_up()).count() > 1 || here.is_none() {
        if used && here.is_none() {
            ui_kit::text(ui, tr!("ui.rev_compare.in_a_setup"), ui_kit::Text::Note("rev_compare_in_a_setup"));
        }
        ui.horizontal_wrapped(|ui| {
            ui_kit::text(ui, tr!("ui.rev_compare.fits"), ui_kit::Text::Inline);
            for (i, p) in found.placings.iter().enumerate().filter(|(_, p)| p.lined_up()) {
                let share = format!("{:.0}", p.share * 100.0);
                let text = tr!("ui.rev_compare.fit", number = &(i + 1).to_string(), share = &share);
                if ui_kit::choice_chip(ui, &format!("rev_compare_fit_{i}"), &text, here == Some(i)).clicked() && here != Some(i) {
                    *ask = Some(Ask::Fit(i));
                }
            }
        });
    }
    ui.columns(2, |half| {
        if let [left, right] = half {
            notes(left, p, hovered);
            ui_kit::text(right, tr!("ui.rev_compare.shape_only"), ui_kit::Text::Note("rev_compare_shape_only"));
        }
    });
}

/// A line for each change; pointing at one lights its faces, a click keeps them lit.
fn list(ui: &mut egui::Ui, rows: &[RevChange], lit: &mut Option<Lit>, hovered: &mut Option<Lit>, len: &dyn Fn(f64) -> String) {
    let height = (ui_kit::row_height() + ui.spacing().item_spacing.y) * LIST_ROWS;
    egui::ScrollArea::vertical().id_salt("rev_compare_rows").max_height(height).auto_shrink([false, true]).show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            for (i, row) in rows.iter().enumerate() {
                let text = format!("{}  {}", i + 1, words(row, len));
                let on = *lit == Some(Lit::Row(i));
                let chip = ui_kit::wide_choice_chip(ui, &format!("rev_compare_row_{i}"), &text, on);
                let dot = chip.rect.left_center() + egui::vec2(6.0, 0.0);
                ui.painter().circle_filled(dot, 3.0, Tone::of(&row.what).color());
                if chip.clicked() {
                    *lit = (!on).then_some(Lit::Row(i));
                }
                if chip.hovered() {
                    *hovered = Some(Lit::Row(i));
                }
            }
        });
    });
}

/// What the two were lined up on, in words. A plate made thinner has every face in place or
/// moved, but none the same all over: each ends a little differently.
fn lined_up_words(same: usize) -> String {
    if same == 0 {
        return tr!("ui.rev_compare.lined_up_on_place").to_string();
    }
    tr!("ui.rev_compare.lined_up_on", count = &same.to_string()).to_string()
}

/// What the two were lined up on.
fn notes(ui: &mut egui::Ui, p: &Placing, hovered: &mut Option<Lit>) {
    let same = p.matches.new.iter().filter(|m| m.state == State::Same).count();
    let on = ui_kit::text(ui, &lined_up_words(same), ui_kit::Text::Note("rev_compare_lined_up_on"));
    if same > 0 && on.hovered() {
        *hovered = Some(Lit::Same);
    }
    let points = p.matches.new.iter().filter(|m| m.state == State::AtPoints).count();
    if points > 0 {
        ui_kit::text(ui, &tr!("ui.rev_compare.at_points", count = &points.to_string()), ui_kit::Text::Note("rev_compare_points"));
    }
}

/// A feature in shop words, with its size.
fn name(kind: &RevKind, len: &dyn Fn(f64) -> String) -> String {
    match kind {
        RevKind::Hole { diameter } => tr!("ui.rev_compare.hole", size = &len(*diameter)).to_string(),
        RevKind::Boss { diameter } => tr!("ui.rev_compare.boss", size = &len(*diameter)).to_string(),
        RevKind::Slot { width, length } => tr!("ui.rev_compare.slot", width = &len(*width), length = &len(*length)).to_string(),
        RevKind::Pocket { width, length } => tr!("ui.rev_compare.pocket", width = &len(*width), length = &len(*length)).to_string(),
        RevKind::Pad { width, length } => tr!("ui.rev_compare.pad", width = &len(*width), length = &len(*length)).to_string(),
        RevKind::Round { radius } => tr!("ui.rev_compare.round", size = &len(*radius)).to_string(),
        RevKind::Cone => tr!("ui.rev_compare.cone").to_string(),
        RevKind::Flat => tr!("ui.rev_compare.flat").to_string(),
        RevKind::Surface => tr!("ui.rev_compare.surface").to_string(),
    }
}

/// A shift in shop words: ".150 in +X, .050 in -Y".
fn shift(by: [f64; 3], len: &dyn Fn(f64) -> String) -> String {
    let parts: Vec<String> = by
        .iter()
        .zip(["X", "Y", "Z"])
        .filter(|(d, _)| d.abs() >= NAMED)
        .map(|(d, axis)| format!("{} {}{axis}", len(d.abs()), if *d < 0.0 { "-" } else { "+" }))
        .collect();
    if parts.is_empty() {
        // Farther than the same, with no one direction that is.
        return len(vec3(by).length());
    }
    parts.join(", ")
}

/// A feature in shop words, without its size: its number says which one it is.
fn short_name(kind: &RevKind) -> String {
    match kind {
        RevKind::Hole { .. } => tr!("ui.rev_compare.short_hole"),
        RevKind::Boss { .. } => tr!("ui.rev_compare.short_boss"),
        RevKind::Slot { .. } => tr!("ui.rev_compare.short_slot"),
        RevKind::Pocket { .. } => tr!("ui.rev_compare.short_pocket"),
        RevKind::Pad { .. } => tr!("ui.rev_compare.short_pad"),
        RevKind::Round { .. } => tr!("ui.rev_compare.short_round"),
        RevKind::Cone => tr!("ui.rev_compare.cone"),
        RevKind::Flat => tr!("ui.rev_compare.flat"),
        RevKind::Surface => tr!("ui.rev_compare.surface"),
    }
    .to_string()
}

/// A row in shop words. What stayed the size it was is named without its size.
fn words(row: &RevChange, len: &dyn Fn(f64) -> String) -> String {
    let sized = matches!(row.what, RevWhat::Resized { .. } | RevWhat::Reshaped | RevWhat::New | RevWhat::Gone);
    let of = |p: &Option<RevPart>| p.as_ref().map(|p| if sized { name(&p.kind, len) } else { short_name(&p.kind) });
    let what = of(&row.old).or_else(|| of(&row.new)).unwrap_or_default();
    let hollow = matches!(row.old.as_ref().map(|p| p.kind), Some(RevKind::Hole { .. } | RevKind::Slot { .. } | RevKind::Pocket { .. }));
    let told = match row.what {
        RevWhat::Moved { by } => tr!("ui.rev_compare.moved_by", what = &what, by = &shift(by, len)),
        RevWhat::Resized { to_mm, .. } => tr!("ui.rev_compare.resized", what = &what, size = &len(to_mm)),
        RevWhat::Offset { out_mm, .. } if hollow && out_mm < 0.0 => tr!("ui.rev_compare.deeper", what = &what, by = &len(-out_mm)),
        RevWhat::Offset { out_mm, .. } if hollow => tr!("ui.rev_compare.shallower", what = &what, by = &len(out_mm)),
        RevWhat::Offset { by, .. } if by[0].abs().max(by[1].abs()) < NAMED && by[2] > 0.0 => {
            tr!("ui.rev_compare.higher", what = &what, by = &len(by[2]))
        }
        RevWhat::Offset { by, .. } if by[0].abs().max(by[1].abs()) < NAMED => tr!("ui.rev_compare.lower", what = &what, by = &len(-by[2])),
        RevWhat::Offset { by, .. } => tr!("ui.rev_compare.moved_by", what = &what, by = &shift(by, len)),
        RevWhat::Through { through: true } => tr!("ui.rev_compare.through", what = &what),
        RevWhat::Through { through: false } => tr!("ui.rev_compare.blind", what = &what),
        RevWhat::Reshaped => match of(&row.new).filter(|n| *n != what) {
            Some(new) => tr!("ui.rev_compare.became", what = &what, new = &new),
            None => tr!("ui.rev_compare.reshaped", what = &what),
        },
        RevWhat::Slight { by_mm, at_points: false } => tr!("ui.rev_compare.slight", what = &what, by = &len(by_mm)),
        RevWhat::Slight { by_mm, at_points: true } => tr!("ui.rev_compare.slight_at_points", what = &what, by = &len(by_mm)),
        RevWhat::Outline => tr!("ui.rev_compare.outline", what = &what),
        RevWhat::New => tr!("ui.rev_compare.is_new", what = &what),
        RevWhat::Gone => tr!("ui.rev_compare.is_gone", what = &what),
        RevWhat::Unsure => tr!("ui.rev_compare.unsure", what = &what),
    }
    .to_string();
    let row_new = row.new.as_ref();
    row.also.iter().fold(told, |row, also| {
        match also {
            RevAlso::Size { to_mm, .. } => tr!("ui.rev_compare.also_size", row = &row, size = &len(*to_mm)),
            RevAlso::Depth { deeper_mm: Some(by) } if *by >= 0.0 => tr!("ui.rev_compare.also_deeper", row = &row, by = &len(*by)),
            RevAlso::Depth { deeper_mm: Some(by) } => tr!("ui.rev_compare.also_shallower", row = &row, by = &len(-by)),
            RevAlso::Depth { deeper_mm: None } => tr!("ui.rev_compare.also_depth", row = &row),
            RevAlso::Sides => {
                let new = row_new.map(|p| name(&p.kind, len)).unwrap_or_default();
                tr!("ui.rev_compare.also_size", row = &row, size = &new)
            }
            RevAlso::Through { through: true } => tr!("ui.rev_compare.also_through", row = &row),
            RevAlso::Through { through: false } => tr!("ui.rev_compare.also_blind", row = &row),
            RevAlso::Shape => tr!("ui.rev_compare.also_shape", row = &row),
        }
        .to_string()
    })
}

#[cfg(test)]
#[path = "manufacture_rev_compare_tests.rs"]
mod tests;
