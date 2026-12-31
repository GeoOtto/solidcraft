//! A library vise in a setup is a component of the design with its jaws inside it: the library's
//! until a person changes it there.

use serde_json::Value;
use solidcraft_derive::json;
use solidcraft_doc::manufacture::model::{
    DatumKind, FixtureConfig, FixtureDatum, FixtureDef, FixtureLibrary, Frame, JawSet, ModelRef, Opening, Setup, SetupFinding, ZeroPick,
};

use super::super::manufacture_fixture_solids::tests::{plain, vise, vise_with_housing, write_vise};
use super::super::manufacture_fixture_solids::{FixtureSolids, fixture_solids, sha256_hex, workholding_key};
use super::super::manufacture_stock_joint;
use super::*;

fn run(s: &mut Session, id: &str, params: Value) -> Value {
    s.execute(id, &params).unwrap_or_else(|e| panic!("{id} {params}: {e}"))
}

/// A library folder with a vise, and a design with a part.
pub(crate) fn job() -> (tempfile::TempDir, Session, FixtureDef) {
    let dir = tempfile::Builder::new().prefix("solidcraft-vise-").tempdir_in(solidcraft_io::vfs::temp_dir()).unwrap();
    let def = vise(&write_vise(dir.path()));
    let mut s = Session { cam_fixture_folder: Some(dir.path().to_string_lossy().into_owned()), ..Session::default() };
    run(&mut s, "solid.box", json!({"length": 60, "width": 50, "height": 30, "body_name": "Part"}));
    (dir, s, def)
}

/// [`job`] with a vise file of its own: no other test's design holds its text.
fn job_with_its_own_file(mark: &str) -> (tempfile::TempDir, Session, FixtureDef) {
    let (dir, s, mut def) = job();
    let file = dir.path().join(&def.model.path);
    let mut text = std::fs::read(&file).unwrap();
    text.extend(format!("\n/* {mark} */\n").bytes());
    std::fs::write(&file, &text).unwrap();
    def.model.sha256 = super::super::manufacture_fixture_solids::sha256_hex(&text);
    (dir, s, def)
}

pub(crate) fn held(id: &str, def: &FixtureDef, config: FixtureConfig) -> FixtureUse {
    FixtureUse { id: id.into(), def: def.clone(), config, at: None, offset: None, idle: false, group: None, joined: None, joint: None, piece: None, jaws: None }
}

pub(crate) fn open(mm: f64) -> FixtureConfig {
    FixtureConfig { opening: Opening::Value { mm }, ..plain() }
}

pub(crate) fn create(s: &mut Session, uses: &[FixtureUse]) -> String {
    run(s, "cam.setup.create", json!({"part_bodies": ["Part"], "workholding": uses}))["setup"].as_str().unwrap().to_string()
}

pub(crate) fn uses(s: &Session, setup: &str) -> Vec<FixtureUse> {
    s.doc.manufacture.setup(setup).unwrap().workholding.clone()
}

pub(crate) fn piece(s: &Session, setup: &str) -> DesignPiece {
    uses(s, setup)[0].piece.clone().unwrap()
}

pub(crate) fn jaw(s: &Session, setup: &str, moves: bool) -> u64 {
    piece(s, setup).moving.iter().find(|c| c.moves == moves && c.set.is_none()).unwrap().component
}

/// The setup as its checks read it.
fn read(s: &Session, setup: &str) -> Setup {
    manufacture_stock_joint::follow(s, s.doc.manufacture.setup(setup).unwrap()).into_owned()
}

pub(crate) fn checked(s: &Session, setup: &str, folder: &Path) -> FixtureSolids {
    fixture_solids(&read(s, setup), Some(folder), None, &|| false).unwrap()
}

pub(crate) fn bodies(s: &Session, component: u64) -> Vec<String> {
    let st = s.model.state();
    let owners = s.doc.model_body_components(&st);
    st.bodies.iter().zip(owners).filter(|(_, o)| *o == component).map(|(b, _)| b.name.clone()).collect()
}

/// Where body `name` is in the whole design, low and high corner.
pub(crate) fn in_design(s: &Session, name: &str) -> ([f64; 3], [f64; 3]) {
    let b = s.world_state().unwrap().body(name).unwrap().body.exact_bounds().unwrap();
    ([b.min.x, b.min.y, b.min.z], [b.max.x, b.max.y, b.max.z])
}

/// Cuts a block off the end of `body`'s top, working in `component`.
pub(crate) fn cut_an_end(s: &mut Session, component: u64, body: &str) {
    let (_, max) = in_design(s, body);
    run(s, "component.activate", json!({"component": component}));
    let corner = [max[0] - 10.0, max[1] - 5.0, max[2] - 10.0];
    run(s, "solid.box", json!({"length": 20, "width": 10, "height": 20, "corner": corner, "operation": "cut", "targets": [body]}));
    run(s, "component.activate", json!({"component": 0}));
}

fn volume(solids: &FixtureSolids, body: &str) -> f64 {
    solids.solids.iter().find(|x| x.body == body).unwrap().solid.volume_at(0.0).unwrap()
}

fn near(a: [f64; 3], b: [f64; 3]) -> bool {
    a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-6)
}

#[test]
fn a_picked_vise_stands_in_the_design_as_open_as_the_setup_has_it() {
    let (dir, mut s, def) = job();
    let before = s.doc.clone();
    let setup = create(&mut s, &[held("v", &def, open(70.0))]);
    let p = piece(&s, &setup);
    assert_eq!((p.names.clone(), p.moving.len()), (vec!["Body".to_string()], 2));
    let c = |id: u64| s.doc.components.iter().find(|c| c.id == id).unwrap().clone();
    assert_eq!(c(p.component).name, "Setup 1, Vise");
    let (fixed, moving) = (jaw(&s, &setup, false), jaw(&s, &setup, true));
    assert_eq!(
        (c(fixed).name.as_str(), c(fixed).parent, c(moving).name.as_str(), c(moving).parent),
        ("Fixed jaw", p.component, "Moving jaw", p.component)
    );
    assert_eq!((bodies(&s, p.component), bodies(&s, fixed), bodies(&s, moving)), (vec!["Body".into()], vec!["Fixed".into()], vec!["Moving".into()]));
    // Every body stands in the design where the checks have it.
    let solids = checked(&s, &setup, dir.path());
    assert!(solids.unchecked.is_empty() && solids.solids.len() == 3, "{:?}", solids.unchecked);
    let w = s.doc.manufacture.setup(&setup).unwrap().wcs.clone();
    for x in &solids.solids {
        let b = x.solid.exact_bounds().unwrap();
        let (min, max) = in_design(&s, &x.body);
        let to = |p: [f64; 3]| [p[0] + w.origin[0], p[1] + w.origin[1], p[2] + w.origin[2]];
        assert!(near(min, to([b.min.x, b.min.y, b.min.z])) && near(max, to([b.max.x, b.max.y, b.max.z])), "{}: {min:?} {max:?} {b:?}", x.body);
        assert!(!s.body_visible(&x.body), "the setup draws {}", x.body);
    }
    // One click on the vise's eye shows the whole of it, and the design holds its text once.
    let o = s.doc.occurrences.iter().find(|o| o.component == p.component).unwrap().id;
    run(&mut s, "browser.visibility", json!({"paths": [[o]], "visible": true}));
    assert!(["Body", "Fixed", "Moving"].iter().all(|b| s.body_visible(b)));
    let texts: Vec<Arc<str>> =
        s.doc.features.iter().filter_map(|f| if let FeatureKind::Import { step, .. } = &f.kind { Some(step.clone()) } else { None }).collect();
    // The last one is the stock's.
    assert!(texts.len() == 4 && texts[..3].iter().all(|t| Arc::ptr_eq(t, &texts[0])));
    assert!(s.doc.timeline_groups.iter().any(|g| g.name == "Vise" && g.features.len() == 3), "folded in one line of the history");
    assert_eq!(s.active_component, 0);
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "edit.undo", json!({}));
    assert_eq!((s.doc.components.len(), s.doc.features.len(), s.doc.manufacture.setups.len()), (before.components.len(), before.features.len(), 0));
}

#[test]
fn an_untouched_vise_is_the_librarys_and_puts_nothing_out_of_date() {
    let (dir, mut s, def) = job();
    let setup = create(&mut s, &[held("v", &def, plain())]);
    let now = read(&s, &setup);
    assert_eq!(changed_parts(&now.workholding[0]), &[]);
    assert!(!now.findings.iter().any(|f| matches!(f, SetupFinding::PieceEdited { .. } | SetupFinding::PieceElsewhere { .. })), "{:?}", now.findings);
    // As one that was never brought in.
    let mut without = now.clone();
    without.workholding[0].piece = None;
    assert_eq!(workholding_key(&now), workholding_key(&without));
    // Renamed bodies and components, and a sketch in it, change no metal.
    let vise = piece(&s, &setup);
    run(&mut s, "body.rename", json!({"body": "Moving", "name": "Slide"}));
    run(&mut s, "component.rename", json!({"component": vise.component, "name": "Left vise"}));
    assert_eq!(workholding_key(&read(&s, &setup)), workholding_key(&without));
    assert_eq!(checked(&s, &setup, dir.path()).solids.len(), 3);
    // One that was not read is not checked, whatever the library has.
    let raw = fixture_solids(s.doc.manufacture.setup(&setup).unwrap(), Some(dir.path()), None, &|| false).unwrap();
    assert!(raw.solids.is_empty() && raw.unchecked.len() == 1);
}

#[test]
fn a_jaw_changed_in_the_design_is_checked_as_it_is_and_slides() {
    let (dir, mut s, def) = job();
    let setup = create(&mut s, &[held("v", &def, open(70.0))]);
    let (key, full) = (workholding_key(&read(&s, &setup)), volume(&checked(&s, &setup, dir.path()), "Moving"));
    let moving = jaw(&s, &setup, true);
    cut_an_end(&mut s, moving, "Moving");
    let now = read(&s, &setup);
    assert!(now.findings.contains(&SetupFinding::PieceEdited { fixture: "v".into() }), "{:?}", now.findings);
    assert_ne!(workholding_key(&now), key);
    let solids = checked(&s, &setup, dir.path());
    assert!(solids.unchecked.is_empty() && solids.solids.len() == 3, "{:?}", solids.unchecked);
    assert!((full - volume(&solids, "Moving") - 10.0 * 5.0 * 10.0).abs() < 1e-3);
    // Opened further, it goes along: only where its component stands changes.
    let y = |s: &Session| in_design(s, "Moving").0[1];
    let was = (y(&s), s.doc.features.len());
    let mut wider = uses(&s, &setup);
    wider[0].config = open(80.0);
    run(&mut s, "cam.setup.update", json!({"setup": setup, "workholding": wider}));
    assert!((y(&s) - was.0 - 10.0).abs() < 1e-6 && s.doc.features.len() == was.1, "{} to {}", was.0, y(&s));
    let solids = checked(&s, &setup, dir.path());
    let b = solids.solids.iter().find(|x| x.body == "Moving").unwrap().solid.exact_bounds().unwrap();
    let origin = s.doc.manufacture.setup(&setup).unwrap().wcs.origin;
    assert!((b.min.y + origin[1] - y(&s)).abs() < 1e-6);
}

/// A gripper step is cut in the jaw as a person changed it, not in the one the library has.
#[test]
fn a_gripper_step_is_cut_in_a_jaw_changed_in_the_design_too() {
    use solidcraft_cam_fixture::pair::{STEP, fit_step};
    let (dir, mut s, def) = job();
    let setup = create(&mut s, &[held("v", &def, open(70.0))]);
    let moving = jaw(&s, &setup, true);
    cut_an_end(&mut s, moving, "Moving");
    let was = volume(&checked(&s, &setup, dir.path()), "Moving");
    let mut on = uses(&s, &setup);
    on[0].config.jaw_set = fit_step(&mut on[0].def).ok();
    run(&mut s, "cam.setup.update", json!({"setup": setup, "workholding": on}));
    let solids = checked(&s, &setup, dir.path());
    assert!(solids.unchecked.is_empty() && solids.solids.len() == 3, "{:?}", solids.unchecked);
    // The end cut off before took up to 10 of the step's 120 along the jaw.
    let out = STEP.deep * (STEP.back + STEP.deep / 2.0);
    let gone = was - volume(&solids, "Moving");
    assert!(gone > out * 110.0 - 1e-3 && gone < out * 120.0 + 1e-3, "{gone}");
}

#[test]
fn a_body_added_in_the_moving_jaw_slides_with_it() {
    let (dir, mut s, def) = job();
    let setup = create(&mut s, &[held("v", &def, open(70.0))]);
    let moving = jaw(&s, &setup, true);
    let (_, max) = in_design(&s, "Moving");
    run(&mut s, "component.activate", json!({"component": moving}));
    run(&mut s, "solid.box", json!({"length": 10, "width": 10, "height": 10, "corner": max, "operation": "new_body", "body_name": "Stop"}));
    run(&mut s, "component.activate", json!({"component": 0}));
    let at = |s: &Session| {
        let solids = checked(s, &setup, dir.path());
        assert!(solids.unchecked.is_empty() && solids.solids.len() == 4, "{:?}", solids.unchecked);
        solids.solids.iter().map(|x| x.solid.exact_bounds().unwrap()).map(|b| b.max.y).fold(f64::MIN, f64::max)
    };
    let was = at(&s);
    let mut wider = uses(&s, &setup);
    wider[0].config = open(80.0);
    run(&mut s, "cam.setup.update", json!({"setup": setup, "workholding": wider}));
    assert!((at(&s) - was - 10.0).abs() < 1e-6);
}

#[test]
fn a_part_that_is_gone_or_mixed_up_is_not_checked_but_kept_off() {
    let (dir, mut s, def) = job();
    let setup = create(&mut s, &[held("v", &def, plain())]);
    let moving = jaw(&s, &setup, true);
    // What a toolpath keeps off, and why it isn't sure.
    let kept_off = |s: &Session| {
        let now = read(s, &setup);
        let got = super::super::manufacture_fixture_solids::solids_to_keep_off(&now, (Some(dir.path()), None), None, &|| false).unwrap();
        (got.solids.iter().map(|x| x.body.clone()).collect::<Vec<_>>(), got.as_drawn.len())
    };
    assert_eq!(kept_off(&s), (vec!["Body".into(), "Fixed".into(), "Moving".into()], 0));
    // The base joined to the jaw would slide with it.
    let one = run(&mut s, "solid.combine", json!({"operation": "join", "target": "Moving", "tools": ["Body"]}));
    let said = checked(&s, &setup, dir.path()).unchecked;
    assert!(said.len() == 1, "{said:?} {one}");
    let (bodies, unsure) = kept_off(&s);
    assert!(unsure == 1 && ["Body", "Fixed", "Moving"].iter().all(|b| bodies.iter().any(|x| x == b)), "{bodies:?} {unsure}");
    run(&mut s, "edit.undo", json!({}));
    // The jaw deleted there.
    run(&mut s, "component.delete", json!({"component": moving}));
    let said = checked(&s, &setup, dir.path()).unchecked;
    assert!(said.len() == 1 && said[0].reason.contains("no longer in the design"), "{said:?}");
    assert_eq!(kept_off(&s), (vec!["Body".into(), "Fixed".into(), "Moving".into()], 1));
}

#[test]
fn a_rolled_back_history_leaves_an_unchanged_vise_checked() {
    let (dir, mut s, def) = job();
    // A cut that takes every body, made before the vise came in.
    run(&mut s, "solid.box", json!({"length": 5, "width": 5, "height": 5, "operation": "cut", "participants": ["*"]}));
    assert!(s.doc.features.iter().any(|f| f.participants.iter().any(|b| b == "*")));
    let setup = create(&mut s, &[held("v", &def, plain())]);
    run(&mut s, "timeline.roll_to", json!({"position": 1}));
    assert!(checked(&s, &setup, dir.path()).unchecked.is_empty());
    run(&mut s, "timeline.roll_to_end", json!({}));
    let moving = jaw(&s, &setup, true);
    cut_an_end(&mut s, moving, "Moving");
    run(&mut s, "timeline.roll_to", json!({"position": 1}));
    let said = checked(&s, &setup, dir.path()).unchecked;
    assert!(said.len() == 1 && said[0].reason.contains("rolled back"), "{said:?}");
}

#[test]
fn two_of_one_vise_are_changed_apart_and_a_saved_file_holds_its_text_once() {
    let (dir, mut s, def) = job();
    let mut second = held("w", &def, plain());
    second.at = Some(Frame { origin: [300.0, 0.0, -100.0], x_axis: [1.0, 0.0, 0.0], z_axis: [0.0, 0.0, 1.0] });
    let setup = create(&mut s, &[held("v", &def, plain()), second]);
    let of = |s: &Session, i: usize| uses(s, &setup)[i].piece.clone().unwrap();
    assert!(of(&s, 0).components().all(|c| of(&s, 1).components().all(|d| c != d)));
    let jaw = of(&s, 1).moving.iter().find(|c| c.moves).unwrap().component;
    let body = bodies(&s, jaw).remove(0);
    cut_an_end(&mut s, jaw, &body);
    let now = read(&s, &setup);
    assert_eq!(now.workholding.iter().map(|u| changed_parts(u).len()).collect::<Vec<_>>(), [0, 1]);
    // Saved, its kept model thrown away and opened again: the same.
    let file = dir.path().join("job.sc");
    run(&mut s, "file.save_as", json!({"path": file, "cache": false}));
    let bytes = std::fs::read(&file).unwrap();
    let names = String::from_utf8_lossy(&bytes);
    let blobs: HashSet<&str> = names.match_indices("blobs/").filter_map(|(i, _)| names.get(i..i + 70)).collect();
    assert_eq!(blobs.len(), 2, "one text for the vises, one for the stock: {blobs:?}");
    let mut again = Session { cam_fixture_folder: s.cam_fixture_folder.clone(), ..Session::default() };
    run(&mut again, "doc.open", json!({"path": file}));
    let now = read(&again, &setup);
    assert_eq!(now.workholding.iter().map(|u| changed_parts(u).len()).collect::<Vec<_>>(), [0, 1], "{:?}", now.workholding[0].piece);
}

#[test]
fn a_setup_from_before_keeps_its_vise_and_the_librarys_copy_again_is_new() {
    let (_dir, mut s, def) = job();
    let folder = s.cam_fixture_folder.take();
    // The library away: saved all the same, drawn from the library.
    let setup = create(&mut s, &[held("v", &def, plain())]);
    assert!(uses(&s, &setup)[0].piece.is_none());
    s.cam_fixture_folder = folder;
    let components = s.doc.components.len();
    let mut wider = uses(&s, &setup);
    wider[0].config = open(80.0);
    run(&mut s, "cam.setup.update", json!({"setup": setup, "workholding": wider}));
    assert_eq!(s.doc.components.len(), components, "nothing was picked");
    // Picked again.
    let mut other = uses(&s, &setup);
    other[0].id = "again".into();
    run(&mut s, "cam.setup.update", json!({"setup": setup, "workholding": other}));
    assert_eq!(s.doc.components.len(), components + 3);
    let first = piece(&s, &setup).component;
    let mut library = uses(&s, &setup);
    library[0].piece = None;
    run(&mut s, "cam.setup.update", json!({"setup": setup, "workholding": library}));
    assert!(piece(&s, &setup).component != first && s.doc.components.len() == components + 3, "the unchanged one went");
    // Gone with the setup, and its stock.
    run(&mut s, "cam.setup.delete", json!({"setup": setup}));
    assert_eq!(s.doc.components.len(), components - 1);
}

#[test]
fn a_jaw_set_swapped_brings_only_its_own_plates() {
    let (dir, mut s, mut def) = job();
    let set = |name: &str, fixed: &str, moving: &str| JawSet {
        name: name.into(),
        fixed_bodies: vec![fixed.into()],
        moving_bodies: vec![moving.into()],
        seat: None,
        grips: Default::default(),
        model: None,
        frame: None,
        replaces: Vec::new(),
        grip_inset: None,
        pair: None,
    };
    // Two sets of plates in the vise's own file.
    let mut lib = Session::default();
    for (name, corner, size) in [
        ("Body", [-60, -40, 0], [120, 130, 50]),
        ("Hard A", [-60, -20, 50], [120, 20, 40]),
        ("Hard B", [-60, 50, 50], [120, 20, 40]),
        ("Soft A", [-60, -20, 50], [120, 20, 45]),
        ("Soft B", [-60, 50, 50], [120, 20, 45]),
    ] {
        run(
            &mut lib,
            "solid.box",
            json!({"length": size[0], "width": size[1], "height": size[2], "corner": corner, "operation": "new_body", "body_name": name}),
        );
    }
    let file = dir.path().join("vise.step");
    run(&mut lib, "file.export", json!({"path": file.to_string_lossy()}));
    def.model.sha256 = super::super::manufacture_fixture_solids::sha256_hex(&std::fs::read(&file).unwrap());
    def.parts.truncate(1);
    def.jaw_sets = vec![set("Hard", "Hard A", "Hard B"), set("Soft", "Soft A", "Soft B")];
    let with = |name: &str| FixtureConfig { jaw_set: Some(name.into()), ..plain() };
    let setup = create(&mut s, &[held("v", &def, with("Hard"))]);
    let sets = |s: &Session| piece(s, &setup).moving.iter().map(|c| (c.set.clone().unwrap(), c.moves)).collect::<Vec<_>>();
    assert_eq!(sets(&s), [("Hard".to_string(), false), ("Hard".to_string(), true)]);
    let vise = piece(&s, &setup).component;
    let swap = |s: &mut Session, name: &str| {
        let mut u = uses(s, &setup);
        u[0].config = with(name);
        run(s, "cam.setup.update", json!({"setup": setup, "workholding": u}));
    };
    swap(&mut s, "Soft");
    assert_eq!((piece(&s, &setup).component, sets(&s)), (vise, vec![("Soft".to_string(), false), ("Soft".to_string(), true)]));
    // A changed plate is kept while another set is fitted, and is there again with its own.
    let plate = piece(&s, &setup).moving[1].component;
    cut_an_end(&mut s, plate, "Soft B");
    let cut = volume(&checked(&s, &setup, dir.path()), "Soft B");
    swap(&mut s, "Hard");
    let solids = checked(&s, &setup, dir.path());
    assert!(solids.unchecked.is_empty() && solids.solids.len() == 3, "{:?}", solids.unchecked);
    assert!(piece(&s, &setup).moving.iter().any(|c| c.component == plate));
    swap(&mut s, "Soft");
    let solids = checked(&s, &setup, dir.path());
    assert!(solids.unchecked.is_empty() && solids.solids.len() == 3, "{:?}", solids.unchecked);
    assert!((volume(&solids, "Soft B") - cut).abs() < 1e-6 && cut < 120.0 * 20.0 * 45.0 - 1.0);
}

/// What the checks say of where the jaws and the floor of the changed vise are now.
fn grip_said(s: &Session, setup: &str, folder: &Path) -> Vec<(bool, Option<f64>)> {
    let of = |f: SetupFinding| if let SetupFinding::PieceGripMoved { floor, by, .. } = f { Some((floor, by)) } else { None };
    checked(s, setup, folder).findings.into_iter().filter_map(of).collect()
}

/// Cuts the box from `lo` to `hi`, in the design's axes, off `body` in `component`.
pub(crate) fn cut_box(s: &mut Session, component: u64, body: &str, lo: [f64; 3], hi: [f64; 3]) {
    run(s, "component.activate", json!({"component": component}));
    let size = [0, 1, 2].map(|k| hi[k] - lo[k]);
    run(s, "solid.box", json!({"length": size[0], "width": size[1], "height": size[2], "corner": lo, "operation": "cut", "targets": [body]}));
    run(s, "component.activate", json!({"component": 0}));
}

#[test]
fn a_jaw_face_or_a_floor_cut_back_is_red_and_says_how_far() {
    let (dir, mut s, def) = job();
    let setup = create(&mut s, &[held("v", &def, plain())]);
    let vise = piece(&s, &setup);
    let (fixed, moving) = (jaw(&s, &setup, false), jaw(&s, &setup, true));
    // An end taken off a jaw changes nothing where it holds.
    let (lo, hi) = in_design(&s, "Moving");
    cut_box(&mut s, moving, "Moving", [lo[0], lo[1], lo[2]], [lo[0] + 5.0, hi[1], hi[2]]);
    assert_eq!(grip_said(&s, &setup, dir.path()), []);
    // The moving jaw's face .050 back.
    cut_box(&mut s, moving, "Moving", lo, [hi[0], lo[1] + 1.27, hi[2]]);
    let said = grip_said(&s, &setup, dir.path());
    assert!(matches!(said[..], [(false, Some(by))] if (by - 1.27).abs() < 1e-6), "{said:?}");
    assert!(SetupFinding::PieceGripMoved { fixture: "v".into(), floor: false, by: Some(1.27) }.is_red());
    run(&mut s, "edit.undo", json!({}));
    // The face of the other one gone over its whole height there: a pocket right through it.
    let (lo, hi) = in_design(&s, "Fixed");
    let across = [lo[0] + 1.0, lo[1] - 1.0, lo[2] + 0.5];
    cut_box(&mut s, fixed, "Fixed", across, [hi[0] - 1.0, hi[1] + 1.0, hi[2] + 1.0]);
    let said = grip_said(&s, &setup, dir.path());
    assert!(matches!(said[..], [(false, None)]), "{said:?}");
    run(&mut s, "edit.undo", json!({}));
    // What the part sits on, .100 lower.
    let (lo, hi) = in_design(&s, "Body");
    cut_box(&mut s, vise.component, "Body", [lo[0], lo[1], hi[2] - 2.54], hi);
    let said = grip_said(&s, &setup, dir.path());
    assert!(matches!(said[..], [(true, Some(by))] if (by - 2.54).abs() < 1e-6), "{said:?}");
}

#[test]
fn a_named_place_the_zero_is_taken_from_is_red_once_it_is_cut() {
    let (dir, mut s, mut def) = job();
    let end = Frame { origin: [-60.0, 25.0, 25.0], x_axis: [0.0, 1.0, 0.0], z_axis: [-1.0, 0.0, 0.0] };
    def.datums = vec![FixtureDatum {
        id: "end".into(),
        name: "Left end".into(),
        kind: DatumKind::Plane,
        frame: end,
        moves_with_jaw: false,
        on_fixed_jaw: false,
    }];
    let setup = create(&mut s, &[held("v", &def, plain())]);
    let vise = piece(&s, &setup).component;
    let said = |s: &Session, datum: Option<&str>| -> Vec<Option<f64>> {
        let mut setup = read(s, &setup);
        let on = |d: &str| ZeroPick::Datum { fixture: "v".into(), datum: d.into() };
        setup.zero_from = datum.map(|d| vec![on(d)]);
        let of = |f: SetupFinding| if let SetupFinding::PieceDatumMoved { by, .. } = f { Some(by) } else { None };
        fixture_solids(&setup, Some(dir.path()), None, &|| false).unwrap().findings.into_iter().filter_map(of).collect()
    };
    assert_eq!(said(&s, Some("end")), []);
    // The other end cut back moves nothing the zero is taken from.
    let (lo, hi) = in_design(&s, "Body");
    cut_box(&mut s, vise, "Body", [hi[0] - 3.0, lo[1], lo[2]], hi);
    assert_eq!(said(&s, Some("end")), []);
    // The end itself .100 back, said only of a zero that is on it.
    cut_box(&mut s, vise, "Body", lo, [lo[0] + 2.54, hi[1], hi[2]]);
    assert!(matches!(said(&s, Some("end"))[..], [Some(by)] if (by - 2.54).abs() < 1e-6), "{:?}", said(&s, Some("end")));
    assert_eq!((said(&s, None), said(&s, Some("another"))), (vec![], vec![]));
    assert!(SetupFinding::PieceDatumMoved { fixture: "v".into(), datum: "Left end".into(), by: Some(2.54) }.is_red());
    run(&mut s, "edit.undo", json!({}));
    // A slot right through, where the named place was.
    let (y, z) = ((lo[1] + hi[1]) / 2.0, (lo[2] + hi[2]) / 2.0);
    cut_box(&mut s, vise, "Body", [lo[0] - 1.0, y - 5.0, z - 5.0], [hi[0] + 1.0, y + 5.0, z + 5.0]);
    assert_eq!(said(&s, Some("end")), [None]);
}

#[test]
fn a_body_put_on_the_vise_or_taken_off_it_is_said_and_isnt_red() {
    let (dir, mut s, _) = job();
    let (def, _) = vise_with_housing(dir.path());
    let setup = create(&mut s, &[held("v", &def, plain())]);
    let vise = piece(&s, &setup).component;
    let said = |s: &Session| -> Vec<SetupFinding> {
        let of = |f: &SetupFinding| matches!(f, SetupFinding::PieceBodyGone { .. } | SetupFinding::PieceBodyStays { .. });
        read(s, &setup).findings.into_iter().filter(of).collect()
    };
    assert_eq!(said(&s), []);
    let (_, max) = in_design(&s, "Moving");
    run(&mut s, "component.activate", json!({"component": vise}));
    let stop = json!({"length": 10, "width": 10, "height": 10, "corner": max, "operation": "new_body", "body_name": "Stop"});
    run(&mut s, "solid.box", stop);
    let stays = SetupFinding::PieceBodyStays { fixture: "v".into(), body: "Stop".into() };
    assert_eq!(said(&s), std::slice::from_ref(&stays));
    run(&mut s, "solid.remove", json!({"bodies": ["Nut"]}));
    run(&mut s, "component.activate", json!({"component": 0}));
    let gone = SetupFinding::PieceBodyGone { fixture: "v".into(), body: "Nut".into() };
    assert_eq!(said(&s), [gone.clone(), stays.clone()]);
    assert!(!gone.is_red() && !stays.is_red());
    // What is there now is what a tool is kept off.
    let solids = checked(&s, &setup, dir.path());
    let names: Vec<&str> = solids.solids.iter().map(|x| x.body.as_str()).collect();
    assert!(solids.unchecked.is_empty() && names.len() == 4 && !names.contains(&"Nut"), "{names:?} {:?}", solids.unchecked);
}

/// The bodies of `s` and their volumes.
fn volumes(s: &Session) -> std::collections::BTreeMap<String, f64> {
    s.model.state().bodies.iter().map(|b| (b.name.clone(), crate::kernel::measure(&b.body).unwrap().volume)).collect()
}

/// [`job`] with the part in a component of its own, held in the vise, and the design itself active.
fn assembly() -> (tempfile::TempDir, Session) {
    let (dir, mut s, def) = job();
    run(&mut s, "component.create", json!({"name": "Block"}));
    run(&mut s, "component.activate", json!({"component": 0}));
    run(&mut s, "component.move_bodies", json!({"bodies": ["Part"], "component": "Block"}));
    create(&mut s, &[held("v", &def, plain())]);
    // Sketches for the cuts below: a disk over the vise's length, and a round bar's line across its jaws.
    run(&mut s, "sketch.create", json!({"plane": "XZ", "name": "Disk"}));
    run(&mut s, "sketch.rectangle.two_point", json!({"p0": [30, -200], "p1": [35, 200]}));
    run(&mut s, "sketch.finish", json!({}));
    run(&mut s, "sketch.create", json!({"plane": "XZ", "name": "Bar"}));
    run(&mut s, "sketch.circle.center", json!({"center": [30, -5], "radius": 2}));
    run(&mut s, "sketch.finish", json!({}));
    run(&mut s, "sketch.create", json!({"plane": "YZ", "name": "Way"}));
    run(&mut s, "sketch.line", json!({"points": [[0, 5], [90, 5]], "ids": ["way"]}));
    run(&mut s, "sketch.finish", json!({}));
    (dir, s)
}

#[test]
fn no_cut_that_names_no_body_takes_a_vise() {
    let (_dir, mut s) = assembly();
    let before = volumes(&s);
    let corner = json!([20, -30, -90]);
    for (command, params) in [
        ("solid.extrude", json!({"sketch": "Bar", "operation": "cut", "distance": 300, "direction": "symmetric"})),
        ("solid.revolve", json!({"sketch": "Disk", "axis": "Z", "operation": "cut"})),
        ("solid.sweep", json!({"sketch": "Bar", "path_sketch": "Way", "path": ["way"], "operation": "cut"})),
        ("solid.hole", json!({"position": [30, 25, 30], "diameter": 6})),
        ("solid.box", json!({"length": 20, "width": 130, "height": 130, "corner": corner, "operation": "cut", "targets": ["*"]})),
        ("solid.cylinder", json!({"radius": 5, "height": 200, "base": [30, 25, -100], "operation": "cut", "targets": ["*"]})),
    ] {
        let asked = params.get("targets").is_some();
        let said = run(&mut s, command, params);
        assert_eq!(said["warning"].as_str().is_some_and(|w| w.contains("fixtures were left out")), asked, "{command}: {said}");
        let now = volumes(&s);
        let changed: Vec<&str> = before.iter().filter(|(n, v)| now.get(*n).is_none_or(|w| (*v - w).abs() > 1e-6)).map(|(n, _)| n.as_str()).collect();
        assert_eq!(changed, ["Part"], "{command}");
        run(&mut s, "edit.undo", json!({}));
    }
}

#[test]
fn a_cut_keeps_the_bodies_on_its_list_through_a_new_name_and_does_without_one_deleted() {
    let (_dir, mut s) = assembly();
    run(&mut s, "solid.box", json!({"length": 60, "width": 20, "height": 30, "corner": [0, 60, 0], "operation": "new_body", "body_name": "Other"}));
    run(&mut s, "component.create", json!({"name": "Second"}));
    run(&mut s, "component.activate", json!({"component": 0}));
    run(&mut s, "component.move_bodies", json!({"bodies": ["Other"], "component": "Second"}));
    let full = volumes(&s)["Other"];
    let cut = run(&mut s, "solid.extrude", json!({"sketch": "Bar", "operation": "cut", "distance": 300, "direction": "symmetric"}));
    let (less, part) = (volumes(&s)["Other"], volumes(&s)["Part"]);
    assert!(less < full - 1.0);
    run(&mut s, "body.rename", json!({"body": "Other", "name": "Block 2"}));
    assert!((volumes(&s)["Block 2"] - less).abs() < 1e-6, "still cut");
    run(&mut s, "component.delete", json!({"component": "Second"}));
    let id = cut["feature"].as_u64().unwrap();
    assert!(s.model.result(id).unwrap().error.is_none());
    assert!((volumes(&s)["Part"] - part).abs() < 1e-6, "still cut");
}

#[test]
fn what_reads_the_whole_design_reads_the_part_and_no_vise_or_stock() {
    let (_dir, mut s, def) = job();
    // The part goes through the vise's bed, and has its color.
    let setup = create(&mut s, &[held("V", &def, open(60.0))]);
    let vise = piece(&s, &setup).component;
    let hidden = bodies(&s, vise);
    assert!(!hidden.is_empty() && s.doc.manufacture.setup(&setup).unwrap().stock_piece.is_some());
    // Shown or not, neither is the part.
    for shown in [false, true] {
        let all: Vec<String> = s.model.state().bodies.iter().map(|b| b.name.clone()).filter(|b| b != "Part").collect();
        run(&mut s, "browser.visibility", json!({"items": all, "visible": shown}));
        // The part is loose in the design, so the design has no component to list.
        let bom = run(&mut s, "assembly.bom", json!({}));
        assert_eq!((bom["rows"].as_array().map(Vec::len), bom["total_occurrences"].as_u64()), (Some(0), Some(0)), "{bom}");
        assert_eq!(run(&mut s, "inspect.interference", json!({}))["interferences"], json!([]));
        assert_eq!(run(&mut s, "inspect.machinability", json!({}))["bodies_checked"], json!(["Part"]));
        let alike = run(&mut s, "select.same_look", json!({"body": "Part"}));
        assert!(!alike.to_string().contains(hidden[0].as_str()), "{alike}");
    }
    // A component of the job's own is the one line.
    run(&mut s, "component.create", json!({"name": "Bracket"}));
    let bom = run(&mut s, "assembly.bom", json!({}));
    assert_eq!((bom["rows"].as_array().map(Vec::len), bom["total_occurrences"].as_u64()), (Some(1), Some(1)), "{bom}");
    run(&mut s, "component.activate", json!({"component": 0}));
    // The vise by its own name is asked for.
    let own = run(&mut s, "assembly.bom", json!({"component": vise}));
    assert!(own["total_occurrences"].as_u64() > Some(0), "its jaws: {own}");
    let with = run(&mut s, "inspect.interference", json!({"bodies": ["Part", hidden[0]]}));
    assert!(with["interferences"].is_array(), "{with}");
}

/// A vise, and a stock, that a person changed stay in the design when the setup lets go of them: they
/// still aren't the part, and don't go out in a file of the whole design.
#[test]
fn a_changed_vise_no_setup_uses_any_more_is_still_not_the_part() {
    let ways: [(&str, &str, Value); 3] = [
        ("the library's copy again", "cam.setup.update", Value::Null),
        ("taken off", "cam.setup.update", json!([])),
        ("its setup deleted", "cam.setup.delete", Value::Null),
    ];
    for (way, cmd, workholding) in ways {
        let (dir, mut s, def) = job();
        let setup = create(&mut s, &[held("V", &def, open(60.0))]);
        let vise = piece(&s, &setup).component;
        let moving = jaw(&s, &setup, true);
        let name = bodies(&s, moving)[0].clone();
        cut_an_end(&mut s, moving, &name);
        run(&mut s, "component.activate", json!({"component": 0}));
        let stock = s.doc.manufacture.setup(&setup).unwrap().stock_piece.as_ref().unwrap().component;
        let mut p = json!({"setup": setup});
        if cmd == "cam.setup.update" {
            let mut library = uses(&s, &setup);
            library[0].piece = None;
            p["workholding"] = if workholding.is_null() { json!(library) } else { workholding };
        }
        run(&mut s, cmd, p);
        assert!(bodies(&s, moving).contains(&name), "{way}: it is the person's own");
        assert!(s.doc.manufacture.unused_pieces.contains(&vise), "{way}");
        assert!(!s.doc.manufacture.unused_pieces.contains(&stock), "{way}: nobody changed the stock");
        // Also once it was saved and opened.
        let file = dir.path().join("job.sc").to_string_lossy().into_owned();
        run(&mut s, "file.save_as", json!({"path": file}));
        let mut opened = Session::default();
        run(&mut opened, "doc.open", json!({"path": file}));
        for s in [&mut s, &mut opened] {
            assert!(super::super::manufacture_fixture_piece::fixture_piece_bodies(s).contains(&name), "{way}");
            let out = dir.path().join("out.step");
            let reply = run(s, "file.export", json!({"path": out.to_string_lossy()}));
            assert!(reply["fixtures_left_out"].to_string().contains(&def.name), "{way}: {reply}");
            let text = std::fs::read_to_string(&out).unwrap();
            assert!(text.contains("Part") && !text.contains(name.as_str()), "{way}");
            let bom = run(s, "assembly.bom", json!({}));
            assert_eq!(bom["rows"].as_array().map(Vec::len), Some(0), "{way}: {bom}");
        }
        // With its eye on, it is still no part of a new setup; named by hand, it goes out.
        run(&mut opened, "browser.visibility", json!({"items": [name], "visible": true}));
        let next = run(&mut opened, "cam.setup.create", json!({"name": "Next"}))["setup"].as_str().unwrap().to_string();
        assert_eq!(opened.doc.manufacture.setup(&next).unwrap().part_bodies, ["Part"], "{way}");
        let out = dir.path().join("named.step");
        run(&mut opened, "file.export", json!({"path": out.to_string_lossy(), "bodies": [name]}));
        assert!(std::fs::read_to_string(&out).unwrap().contains(name.as_str()), "{way}");
        // A copy a person makes of it is a component as any other.
        let copy = run(&mut opened, "component.paste_new", json!({"component": vise}));
        let copy = copy["component"].as_u64().unwrap_or_else(|| panic!("{copy}"));
        assert!(!opened.doc.manufacture.workholding().contains(&copy), "{way}");
        // Deleted, nothing remembers it.
        run(&mut opened, "component.delete", json!({"component": vise}));
        assert!(opened.doc.manufacture.unused_pieces.is_empty(), "{way}");
        // Undone it is the setup's again.
        run(&mut s, "edit.undo", json!({}));
        assert!(s.doc.manufacture.unused_pieces.is_empty() && piece(&s, &setup).component == vise, "{way}");
    }
}

#[test]
fn a_jaw_that_moves_in_one_setup_is_no_news_to_another() {
    let (_dir, mut s, def) = job();
    let first = create(&mut s, &[held("V", &def, open(60.0))]);
    let as_came = super::super::manufacture_fixture_left_out::as_they_came(&s);
    let state = s.model.state();
    let of_vise: std::collections::HashSet<String> = piece(&s, &first).components().flat_map(|c| bodies(&s, c)).collect();
    assert_eq!(as_came, of_vise, "of {:?}", state.bodies.iter().map(|b| &b.name).collect::<Vec<_>>());
    // One a person worked on is.
    let moving = jaw(&s, &first, true);
    let name = bodies(&s, moving).remove(0);
    cut_an_end(&mut s, moving, &name);
    assert!(!super::super::manufacture_fixture_left_out::as_they_came(&s).contains(&name));
}

#[test]
fn change_in_design_opens_the_vise_and_brings_in_one_the_library_didnt_give() {
    let (_dir, mut s, def) = job();
    // The library is out of reach when the setup is saved: it is saved all the same, and says so.
    let folder = s.cam_fixture_folder.replace("/no such folder".into());
    let made = run(&mut s, "cam.setup.create", json!({"part_bodies": ["Part"], "workholding": [held("v", &def, open(70.0))]}));
    let setup = made["setup"].as_str().unwrap().to_string();
    assert_eq!(made["not_in_design"], json!([def.called()]), "{made}");
    assert!(uses(&s, &setup)[0].piece.is_none());
    let refused = s.execute("cam.setup.fixture_in_design", &json!({"setup": setup, "fixture": "v"})).unwrap_err().to_string();
    assert!(refused.contains("can't be read"), "{refused}");
    // Pressed once the library is back, it comes in, shown and ready to work in.
    s.cam_fixture_folder = folder;
    let now = run(&mut s, "cam.setup.fixture_in_design", json!({"setup": setup, "fixture": "v"}));
    let p = piece(&s, &setup);
    assert_eq!((now["component"].as_u64(), s.active_component), (Some(p.component), p.component));
    assert!(["Body", "Fixed", "Moving"].iter().all(|b| s.body_visible(b)));
    // Shown and worked in, it is still no part of a setup that names none.
    let next = run(&mut s, "cam.setup.create", json!({"workholding": []}))["setup"].as_str().unwrap().to_string();
    assert_eq!(s.doc.manufacture.setup(&next).unwrap().part_bodies, ["Part"]);
    // Pressed again, it is the same one; with the history rolled back there is nothing to open.
    run(&mut s, "component.activate", json!({"component": 0}));
    let again = run(&mut s, "cam.setup.fixture_in_design", json!({"setup": setup, "fixture": "v"}));
    assert_eq!((again["component"].as_u64(), piece(&s, &setup)), (Some(p.component), p));
    assert!(s.execute("cam.setup.fixture_in_design", &json!({"setup": setup, "fixture": "w"})).is_err());
    run(&mut s, "component.activate", json!({"component": 0}));
    run(&mut s, "timeline.roll_to", json!({"position": 1}));
    assert!(s.execute("cam.setup.fixture_in_design", &json!({"setup": setup, "fixture": "v"})).is_err());
}

/// A toolpath is held against the bodies of the design: a vise that only moved is no news to it, and
/// one that is the part of another setup is.
#[test]
fn a_fixture_that_is_the_part_of_another_setup_is_news_once_it_moves() {
    let (_dir, mut s, def) = job();
    let setup = create(&mut s, &[held("v", &def, plain())]);
    let vise = piece(&s, &setup).component;
    let occurrence = s.doc.occurrences.iter().find(|o| o.component == vise).unwrap().id;
    run(&mut s, "occurrence.ground", json!({"occurrence": occurrence, "grounded": false}));
    let mut moved_is_news = |part: &str| {
        let other = run(&mut s, "cam.setup.create", json!({"part_bodies": [part], "workholding": []}))["setup"].as_str().unwrap().to_string();
        let op = faced(&mut s, &other);
        let of = |s: &Session| crate::cmd::manufacture_toolpath::made_from(s).iter().find(|(o, _)| *o == op).map(|(_, m)| m.clone()).unwrap();
        let before = of(&s);
        run(&mut s, "occurrence.move", json!({"occurrence": occurrence, "translate": [0, 0, 7], "capture": true}));
        let news = of(&s) != before;
        run(&mut s, "edit.undo", json!({}));
        news
    };
    assert_eq!((moved_is_news("Part"), moved_is_news("Body")), (false, true));
}

/// What a save brings in, read before it, is taken from there.
#[test]
fn a_save_takes_what_was_read_before_it() {
    let (_dir, mut s, mut def) = job_with_its_own_file("read ahead");
    let v = held("v", &def, open(70.0));
    to_bring_in(&s, None, Some(std::slice::from_ref(&v)), None).unwrap().run();
    let ahead = || READ_AHEAD.lock().unwrap().iter().any(|(sha, _)| *sha == def.model.sha256);
    assert!(ahead());
    let setup = create(&mut s, std::slice::from_ref(&v));
    assert!(!ahead());
    assert_eq!(piece(&s, &setup).names, ["Body"]);
    // It is there now: moved or opened, it brings in nothing more. A second vise does.
    let moved = held("v", &def, open(60.0));
    assert!(to_bring_in(&s, Some(&setup), Some(std::slice::from_ref(&moved)), None).is_none());
    // Opened in Design it is there already; one an older setup has only in the library is read first.
    assert!(to_bring_in(&s, Some(&setup), None, Some("v")).is_none());
    let mut older = s.scratch();
    super::super::manufacture::manufacture(&mut older).setup_mut(&setup).unwrap().workholding[0].piece = None;
    assert!(to_bring_in(&older, Some(&setup), None, None).is_none());
    assert!(to_bring_in(&older, Some(&setup), None, Some("v")).is_some());
    assert!(to_bring_in(&s, Some(&setup), Some(&[moved, held("w", &def, open(60.0))]), None).is_some());
    // A file that can't be read is left for the save, which says so.
    def.model.sha256 = "0".into();
    to_bring_in(&s, None, Some(&[held("x", &def, open(60.0))]), None).unwrap().run();
}

/// A face toolpath in `setup`, made.
fn faced(s: &mut Session, setup: &str) -> String {
    let tool = json!({
        "id": "T1", "number": 1, "length_offset": 1, "diameter_offset": 1, "kind": "flat_end_mill", "description": "10 mm",
        "vendor": null, "product_id": null, "diameter": 10.0, "corner_radius": 0.0, "tip_angle": null, "flute_length": 22.0,
        "shoulder_length": 25.0, "body_length": 40.0, "overall_length": 75.0, "shaft_diameter": 10.0, "flutes": 3,
        "thread_pitch": null, "material": "carbide", "coolant": "flood", "holder": null, "presets": []
    });
    if s.doc.manufacture.tool("T1").is_none() {
        run(s, "cam.tools.add", json!({"tools": [tool]}));
    }
    let passes = json!({"top": 30.0, "bottom": 29.0, "stepdown": 1.0, "stepover": 7.0, "radial_stock_to_leave": 0.0,
        "axial_stock_to_leave": 0.0, "clearance_height": 60.0, "retract_height": 50.0, "ramp_angle": null, "lead_radius": 0.0});
    let face = json!({"setup": setup, "tool": "T1", "spindle_rpm": 8000.0, "cutting_feed": 1000.0, "plunge_feed": 300.0,
        "kind": {"kind": "three_axis", "strategy": "face", "passes": passes}});
    let op = run(s, "cam.operation.create", face)["operation"].as_str().unwrap().to_string();
    run(s, "cam.operation.generate", json!({"operation": op}));
    op
}

/// The solids of a setup by body, low and high corner, and what is said of its fixtures.
fn seen(s: &Session, setup: &str, folder: Option<&Path>) -> (Vec<String>, Vec<SetupFinding>, Vec<String>) {
    let x = fixture_solids(&read(s, setup), folder, None, &|| false).unwrap();
    let solids = x.solids.iter().map(|b| format!("{} {:?}", b.body, b.solid.exact_bounds().unwrap())).collect();
    (solids, x.findings, x.unchecked.into_iter().map(|u| u.reason).collect())
}

/// At home with the shop's folder away, or with none set: a vise in the design is read from the
/// file's own text the design holds, and what was made at the shop is as current.
#[test]
fn a_vise_in_the_design_is_checked_drawn_and_current_with_the_shops_folder_away() {
    use crate::cmd::manufacture_fixture_files::{fixture_files_ready, fixture_folder_away};
    use crate::cmd::manufacture_toolpath::current_toolpath;
    let (dir, mut s, def) = job();
    let setup = create(&mut s, &[held("v", &def, plain())]);
    let library = FixtureLibrary { name: "Shop".into(), fixtures: vec![def.clone()], default_fixture: None };
    std::fs::write(dir.path().join(solidcraft_cam_fixture::LIBRARY_FILE), solidcraft_cam_fixture::write(&library).unwrap()).unwrap();
    let op = faced(&mut s, &setup);
    let made = current_toolpath(&s, &op).unwrap();
    assert!(made.moves.len() > 10);
    let at_the_shop = seen(&s, &setup, Some(dir.path()));
    assert!(at_the_shop.0.len() == 3 && at_the_shop.2.is_empty(), "{at_the_shop:?}");
    let away = dir.path().with_extension("away");
    for folder in [Some(away.to_string_lossy().into_owned()), None] {
        s.cam_fixture_folder.clone_from(&folder);
        assert_eq!(seen(&s, &setup, folder.as_deref().map(Path::new)), at_the_shop, "{folder:?}");
        assert!(Arc::ptr_eq(&current_toolpath(&s, &op).unwrap(), &made), "{folder:?}: as current as at the shop");
        assert!(fixture_files_ready(&s) && !fixture_folder_away(&s), "live updates go on");
        run(&mut s, "cam.operation.generate", json!({"operation": op}));
        assert_eq!(current_toolpath(&s, &op).unwrap().moves, made.moves);
        // The jaw a person changed is the design's as before, and the rest is the file's.
        let (body, moving) = ("Moving", jaw(&s, &setup, true));
        cut_an_end(&mut s, moving, body);
        let changed = seen(&s, &setup, folder.as_deref().map(Path::new));
        assert!(changed.2.is_empty() && changed.0[..2] == at_the_shop.0[..2], "{changed:?}");
        run(&mut s, "edit.undo", json!({}));
        run(&mut s, "cam.operation.generate", json!({"operation": op}));
    }
    // Another setup on the same vise gets its own from there too.
    let second = create(&mut s, &[held("w", &def, plain())]);
    assert!(uses(&s, &second)[0].piece.is_some());
}

/// A job saved at the shop opens at home with its toolpaths: what they were made from is all in it.
#[test]
fn a_job_opened_with_the_shops_folder_away_has_its_saved_toolpaths() {
    use crate::cmd::manufacture_saved_toolpaths::saved;
    let (dir, mut s, mut def) = job();
    // The vise has other jaws too, in a file of their own, and they aren't on it: the design doesn't
    // hold that file, and nothing is read from it.
    let step = std::fs::read_to_string(dir.path().join("vise.step")).unwrap() + "\n";
    std::fs::write(dir.path().join("others.step"), &step).unwrap();
    let others = ModelRef { path: "others.step".into(), sha256: sha256_hex(step.as_bytes()) };
    def.jaw_sets.push(JawSet {
        name: "Others".into(),
        fixed_bodies: vec!["Fixed".into()],
        moving_bodies: vec!["Moving".into()],
        seat: None,
        grips: Default::default(),
        model: Some(others),
        frame: None,
        replaces: vec!["Fixed".into(), "Moving".into()],
        grip_inset: None,
        pair: None,
    });
    let setup = create(&mut s, &[held("v", &def, plain())]);
    let library = FixtureLibrary { name: "Shop".into(), fixtures: vec![def.clone()], default_fixture: None };
    std::fs::write(dir.path().join(solidcraft_cam_fixture::LIBRARY_FILE), solidcraft_cam_fixture::write(&library).unwrap()).unwrap();
    let op = faced(&mut s, &setup);
    let made = crate::cmd::manufacture_toolpath::current_toolpath(&s, &op).unwrap();
    assert!(made.moves.len() > 10);
    let file = dir.path().join("job.sc");
    run(&mut s, "file.save", json!({"path": file.to_string_lossy()}));
    drop(s);
    let away = dir.path().with_extension("away");
    for folder in [Some(dir.path()), Some(away.as_path()), None] {
        let mut s = Session::default();
        run(&mut s, "doc.open", json!({"path": file.to_string_lossy()}));
        s.cam_fixture_folder = folder.map(|f| f.to_string_lossy().into_owned());
        let taken = saved(&s, &s.world_state().unwrap(), &op).map(|(t, _)| t.moves);
        assert_eq!(taken.as_ref(), Some(&made.moves), "{folder:?}");
    }
    // One changed at the shop since is no longer what it was made round.
    std::fs::write(dir.path().join("vise.step"), b"another").unwrap();
    let mut s = Session::default();
    run(&mut s, "doc.open", json!({"path": file.to_string_lossy()}));
    s.cam_fixture_folder = Some(dir.path().to_string_lossy().into_owned());
    assert!(saved(&s, &s.world_state().unwrap(), &op).is_none());
}

/// The folder is there and the file is not: the design's copy, and one plain line. One that is there
/// and can't be read, or is another file, is no reason to take the design's.
#[test]
fn a_file_gone_from_the_library_is_said_and_one_changed_or_unreadable_is_not_replaced() {
    use crate::cmd::manufacture_fixture_files::{fixture_read_from_design, fixtures_from_design, read_again};
    let (dir, mut s, def) = job();
    let setup = create(&mut s, &[held("v", &def, plain())]);
    let file = dir.path().join("vise.step");
    let shop = seen(&s, &setup, Some(dir.path()));
    let text = std::fs::read(&file).unwrap();
    std::fs::remove_file(&file).unwrap();
    let gone = seen(&s, &setup, Some(dir.path()));
    let said = SetupFinding::ModelFromDesign { fixture: "v".into(), path: "vise.step".into() };
    assert!(!said.is_red());
    assert_eq!((gone.0, gone.2), (shop.0.clone(), vec![]));
    assert!(gone.1.contains(&said), "{:?}", gone.1);
    let placed = run(&mut s, "cam.setup.placement", json!({"setup": setup, "folder": dir.path().to_string_lossy()}));
    assert!(placed["findings"].to_string().contains("model_from_design"), "{placed}");
    // The form says it on that vise, and nothing when the whole folder is out of reach.
    let library = FixtureLibrary { name: "Shop".into(), fixtures: vec![def.clone()], default_fixture: None };
    std::fs::write(dir.path().join(solidcraft_cam_fixture::LIBRARY_FILE), solidcraft_cam_fixture::write(&library).unwrap()).unwrap();
    for (folder, there) in [(dir.path().to_path_buf(), true), (dir.path().with_extension("away"), false)] {
        s.cam_fixture_folder = Some(folder.to_string_lossy().into_owned());
        read_again(&s);
        assert_eq!((fixtures_from_design(&s), fixture_read_from_design(&s, &def)), (true, there), "{folder:?}");
    }
    // There, and not to be read.
    std::fs::create_dir(&file).unwrap();
    let unread = seen(&s, &setup, Some(dir.path()));
    assert!(unread.0.is_empty() && unread.2[0].contains("can't be read"), "{unread:?}");
    std::fs::remove_dir(&file).unwrap();
    std::fs::write(&file, b"another").unwrap();
    let other = seen(&s, &setup, Some(dir.path()));
    assert!(other.0.is_empty() && other.2[0].contains("changed"), "{other:?}");
    std::fs::write(&file, &text).unwrap();
    assert_eq!(seen(&s, &setup, Some(dir.path())), shop);
    s.cam_fixture_folder = Some(dir.path().to_string_lossy().into_owned());
    read_again(&s);
    assert!(!fixture_read_from_design(&s, &def), "back in the library");
}

/// A vise the design has no component of says what it did: nothing stands in for its file.
#[test]
fn a_vise_that_is_not_in_the_design_is_missed_as_before() {
    let (dir, mut s, def) = job_with_its_own_file("not in the design");
    let away = dir.path().with_extension("away");
    s.cam_fixture_folder = Some(away.to_string_lossy().into_owned());
    let setup = create(&mut s, &[held("v", &def, plain())]);
    assert!(uses(&s, &setup)[0].piece.is_none());
    let x = seen(&s, &setup, Some(&away));
    assert!(x.0.is_empty() && x.2[0].contains("missing"), "{x:?}");
    let x = seen(&s, &setup, None);
    assert!(x.0.is_empty() && x.2[0].contains("no fixture library folder"), "{x:?}");
}

/// A model bigger than is read whole at each look has the same stamp from its file and from the
/// design's text, or every toolpath held in it would be out of date at home (Verify Vera, 2026-12-30).
#[test]
fn a_big_vise_file_has_one_stamp_at_the_shop_and_at_home() {
    use crate::cmd::manufacture_fixture_files::Stamps;
    let (dir, mut s, mut def) = job();
    let file = dir.path().join("vise.step");
    let mut text = std::fs::read_to_string(&file).unwrap();
    text.push_str(&" ".repeat(9 << 20));
    std::fs::write(&file, &text).unwrap();
    def.model.sha256 = crate::cmd::manufacture_fixture_solids::sha256_hex(text.as_bytes());
    create(&mut s, &[held("v", &def, plain())]);
    offer(&s);
    let shop = Stamps::read(dir.path(), [&def.model]);
    assert_eq!(shop.model("vise.step"), def.model.sha256);
    let home = Stamps::read(&dir.path().with_extension("away"), [&def.model]);
    assert_eq!(home.model("vise.step"), shop.model("vise.step"));
    // Another file of another size is seen as one.
    std::fs::write(&file, text + " ").unwrap();
    assert_ne!(Stamps::read(dir.path(), [&def.model]).model("vise.step"), shop.model("vise.step"));
}

/// What was refused beside the window is asked for again once the design holds it.
#[test]
fn a_vise_refused_for_the_window_is_asked_for_again_once_the_design_has_it() {
    use crate::cmd::manufacture_fixture_solids::{ModelsWaiting, solids_in_memory};
    let (dir, mut s, def) = job_with_its_own_file("refused");
    let away = dir.path().with_extension("away");
    let in_memory = |setup: &Setup| solids_in_memory(setup, Some(&away), None, &|_| true).unwrap();
    let look = || ModelsWaiting::of(&away, &def.model).run();
    // No design has it yet.
    s.cam_fixture_folder = Some(away.to_string_lossy().into_owned());
    let setup = create(&mut s, &[held("v", &def, plain())]);
    let without = read(&s, &setup);
    s.cam_fixture_folder = Some(dir.path().to_string_lossy().into_owned());
    assert!(in_memory(&without).unchecked[0].reason.contains("still being read"));
    look();
    assert!(in_memory(&without).unchecked[0].reason.contains("missing"));
    let setup = create(&mut s, &[held("v", &def, plain())]);
    let now = read(&s, &setup);
    look();
    let x = in_memory(&now);
    assert!(x.unchecked.is_empty() && x.solids.len() == 3, "{:?}", x.unchecked);
}

/// A toolpath started from the design's copy keeps to it when the folder comes back meanwhile with
/// another file in it, and so does one started from the file.
#[test]
fn a_toolpath_keeps_to_the_vise_it_started_with_when_the_folder_comes_back() {
    use crate::cmd::manufacture_fixture_files::Stamps;
    use crate::cmd::manufacture_fixture_solids::solids_to_keep_off;
    let (dir, mut s, def) = job();
    let setup = create(&mut s, &[held("v", &def, plain())]);
    let now = read(&s, &setup);
    let (here, back) = (dir.path().join("vise.step"), dir.path().join("back.step"));
    std::fs::rename(&here, &back).unwrap();
    let started = Stamps::read(dir.path(), [&def.model]);
    std::fs::write(&here, b"another").unwrap();
    let kept = solids_to_keep_off(&now, (Some(dir.path()), Some(&started)), None, &|| false).unwrap();
    assert!(kept.unchecked.is_empty() && kept.solids.len() == 3, "{:?}", kept.unchecked);
    let next = Stamps::read(dir.path(), [&def.model]);
    assert!(!solids_to_keep_off(&now, (Some(dir.path()), Some(&next)), None, &|| false).unwrap().unchecked.is_empty(), "the next one sees it");
}

/// George ticks a second vise for the same part: its jaws close on its copy in the design too.
#[test]
fn a_vise_ticked_for_the_same_part_closes_on_its_copy_in_the_design() {
    use solidcraft_doc::manufacture::model::WorkOffset;
    let (_dir, mut s, def) = job();
    let g = |number: u8| Some(WorkOffset::Standard { number });
    let first = FixtureUse { offset: g(54), ..held("v", &def, plain()) };
    let second = FixtureUse { offset: g(55), at: Some(Frame { origin: [300.0, 0.0, -50.0], ..Frame::IDENTITY }), ..held("v2", &def, plain()) };
    // The stock is 58 wide, and an empty vise stands open 50.
    let params = json!({"part_bodies": ["Part"], "stock_around": {"side": 4, "top": 0, "bottom": 0}, "workholding": [first, second]});
    let setup = run(&mut s, "cam.setup.create", params)["setup"].as_str().unwrap().to_string();
    let apart = |s: &Session| {
        let of = |k: usize, moves: bool| {
            let piece = uses(s, &setup)[k].piece.clone().unwrap();
            let jaw = piece.moving.iter().find(|c| c.moves == moves).unwrap().component;
            in_design(s, &bodies(s, jaw)[0]).0
        };
        let far = |moves: bool| of(1, moves)[1] - of(0, moves)[1];
        far(true) - far(false)
    };
    assert!((apart(&s) + 8.0).abs() < 1e-6, "standing empty: {}", apart(&s));
    run(&mut s, "cam.setup.update", json!({"setup": setup, "run_on": ["v2"]}));
    assert_eq!(read(&s, &setup).runs().len(), 2, "{:?}", read(&s, &setup).run_findings());
    assert!(apart(&s).abs() < 1e-6, "on its copy: {}", apart(&s));
    for u in uses(&s, &setup) {
        assert!(!super::super::manufacture_fixture_piece::piece_elsewhere(&s, &u.piece.unwrap()), "{} is where the setup has it", u.id);
    }
    run(&mut s, "cam.setup.update", json!({"setup": setup, "run_on": []}));
    assert!((apart(&s) + 8.0).abs() < 1e-6, "empty again: {}", apart(&s));
}
