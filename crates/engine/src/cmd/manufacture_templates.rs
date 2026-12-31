//! Setup templates (`cam.setup.templates`, `cam.setup.template_params`, `cam.setup.from_template`,
//! `cam.setup.save_template`): a shop's saved way of starting a setup on a machine, like a CAM
//! template per machine ("UMC-500 A: vise on riser"). A template is one JSON file in the fixture
//! library folder's `templates/` folder, so every PC sees the same list and two PCs never write one
//! file. It holds the setup's choices, not a design: the machine, the stock (sized around the part
//! or of fixed sizes), which way the part sits, the work offset, and the fixtures by their library
//! ids with how each is set up, and a zero on those fixtures' named places (a vise's fixed jaw
//! face, bed and center). Making a setup copies each fixture's current definition from the
//! library, as the setup form does.
//!
//! George's rule (2026-12-05): a template always makes its setup. A fixture or machine it names
//! that is not there is left out and said as a finding.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use solidcraft_cam_fixture::zero_places::VisePlace;
use solidcraft_cam_fixture::{self as fixture, LIBRARY_FILE};
use solidcraft_doc::manufacture::model::{
    FixtureConfig, FixtureDef, FixtureGroup, FixtureUse, Frame, JawBlank, RunOrder, Setup, SetupFinding, Stock, StockRule, Vec3, WorkOffset, ZeroPick,
};

use super::CommandSpec;
use crate::params::bad;
use crate::schema::manufacture_templates::*;
use crate::schema::{TypedContract, output_schema_for};
use crate::{Result, Session};

/// The folder in a fixture library folder that holds the templates.
pub const TEMPLATES_FOLDER: &str = "templates";
/// The template file format this build writes.
pub const TEMPLATE_VERSION: u32 = 1;
/// The largest template file read, in bytes.
const MAX_TEMPLATE_BYTES: u64 = 1 << 20;
/// The most template files listed.
const MAX_TEMPLATES: usize = 1000;
/// The longest template id.
const MAX_ID_CHARS: usize = 80;

const LIST: TypedContract<SetupTemplatesParams> = TypedContract::new();
const FILL: TypedContract<SetupTemplateParams> = TypedContract::new();
const FROM: TypedContract<SetupFromTemplateParams> = TypedContract::new();
const SAVE: TypedContract<SetupSaveTemplateParams> = TypedContract::new();

pub static COMMANDS: &[CommandSpec] = &[
    CommandSpec::new("cam.setup.templates", "Setup Templates", crate::checked!("cam.setup.templates", list))
        .icon("cam_template")
        .contract(&LIST)
        .output(output_schema_for::<SetupTemplates>)
        .noundo()
        .read_only()
        .doc_only()
        .params("folder: the fixture library folder; machine? → templates: [{id, name, machine?, default, notes, fixtures: [id]}] (by machine; its default, else the first by name, first), problems: [{file, message}]"),
    CommandSpec::new("cam.setup.template_params", "Setup Template Choices", crate::checked!("cam.setup.template_params", fill))
        .icon("cam_template")
        .contract(&FILL)
        .output(output_schema_for::<SetupTemplateFill>)
        .noundo()
        .read_only()
        .doc_only()
        .params("folder; template: id → params (for cam.setup.create), preview ({machine?, stock?, stock_rule?, off_center?, over_part?, wcs, workholding, run_on?, run_order?, zero_from} as a setup holds them), findings: [text]"),
    CommandSpec::new("cam.setup.from_template", "New Setup from Template", crate::checked!("cam.setup.from_template", from_template))
        .icon("cam_template")
        .contract(&FROM)
        .output(output_schema_for::<SetupFromTemplate>)
        .params("folder; template: id; setup?: cam.setup.create parameters that win over the template's → setup: id, findings: [text] (what the template named that was left out), offset_changed?: text (the work offset followed the fixture holding the stock)"),
    CommandSpec::new("cam.setup.save_template", "Save as Template", crate::checked!("cam.setup.save_template", save))
        .icon("cam_template")
        .contract(&SAVE)
        .output(output_schema_for::<SetupTemplateSaved>)
        .noundo()
        .doc_only()
        .params("folder; setup: id; name; id? (from the name); notes?; default?; replace? → template: id, replaced, left_out: [stock | stock_place | design_fixtures | joints | material | zero] (what the setup has that a template can't keep)"),
];

fn one() -> u32 {
    TEMPLATE_VERSION
}

/// A fixture in a template: the library fixture by id, how it is set up, and where a fixture with
/// no seat stands. Fields a newer build wrote are kept.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TemplateFixture {
    pub fixture: String,
    /// The use's own id in the setup, when it is not the fixture's (a second vise of one kind).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub id: String,
    pub config: FixtureConfig,
    /// Two different jaws picked for it: `config` then names none, as the pick is made again from
    /// the library's jaws (`cam_fixture::pair`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jaws: Option<TemplateJaws>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<Frame>,
    /// The work offset this fixture's parts run in (`FixtureUse::offset`): a VF-2SS template
    /// with three vises keeps G54, G55 and G56, one per vise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<WorkOffset>,
    /// It holds no stock (`FixtureUse::idle`): the second vise of a built fixture.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub idle: bool,
    /// The built fixture it came from (`FixtureUse::group`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<FixtureGroup>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// The jaw set each side of a vise is from; `None` for the jaw the fixture's model shows.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TemplateJaws {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fixed: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub moving: Option<String>,
    /// The vise's own jaws with a gripper step cut in them.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub step: bool,
    /// Soft jaws as blanks of these sizes in place of the vise's own, the fixed side's and the moving side's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blank: Option<Box<[JawBlank; 2]>>,
}

/// A template file. Fields a newer build wrote are kept, on read and on write.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Template {
    #[serde(default = "one")]
    pub version: u32,
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub notes: String,
    /// The one a plain New Setup on its machine starts from.
    #[serde(default, skip_serializing_if = "is_false")]
    pub default: bool,
    /// The stock: its kind and, with `stock_rule`, how it is sized around the part; without, its
    /// fixed sizes (where it sits comes from the part).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stock: Option<Stock>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stock_rule: Option<StockRule>,
    /// How far a stock of fixed sizes stands off the middle of the part, in X and Y; `None`: on it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub off_center: Option<[f64; 2]>,
    /// How far such a stock's top stands over the part's; `None`: level with it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub over_part: Option<f64>,
    /// Which way the part sits: the tool axis and X, in the design. `None`: as the job sets it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub z_axis: Option<Vec3>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub x_axis: Option<Vec3>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<WorkOffset>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub workholding: Vec<TemplateFixture>,
    /// The other vises the same part is cut in, by use id ([`Setup::run_on`]), and their order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub run_on: Vec<String>,
    #[serde(default, skip_serializing_if = "is_default")]
    pub run_order: RunOrder,
    /// The zero, by what every job has: named places on the template's own fixtures ("fixed jaw
    /// face, vise bed, center") and sides of the stock or the part, each maybe a typed distance
    /// off ([`any_job_has`]). Picks on one job's faces are never kept in a template.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub zero_from: Vec<ZeroPick>,
    /// Operations a setup starts with (probing, later); kept, not used yet.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub operations: Vec<Value>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

fn is_false(b: &bool) -> bool {
    !*b
}

fn is_default<T: Default + PartialEq>(v: &T) -> bool {
    *v == T::default()
}

/// A template id: what was given, or the name, in lower case, letters and digits with `-`
/// between words. Never a path.
pub fn template_id(text: &str) -> Option<String> {
    let mut id = String::new();
    for ch in text.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            id.push(ch.to_ascii_lowercase());
        } else if !id.is_empty() && !id.ends_with('-') {
            id.push('-');
        }
    }
    let id = id.trim_end_matches('-').to_string();
    (!id.is_empty() && id.chars().count() <= MAX_ID_CHARS).then_some(id)
}

fn templates_dir(cmd: &str, folder: &str) -> Result<PathBuf> {
    let dir = Path::new(folder);
    if folder.trim().is_empty() || !dir.is_dir() {
        return Err(bad(cmd, format!("{folder:?} is not a folder")));
    }
    Ok(dir.join(TEMPLATES_FOLDER))
}

/// Every template file in the folder, read; each one that can't be read with why.
fn read_all(cmd: &str, folder: &str) -> Result<(Vec<Template>, Vec<Value>)> {
    let dir = templates_dir(cmd, folder)?;
    let mut templates = Vec::new();
    let mut problems = Vec::new();
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Ok((templates, problems));
    };
    let mut paths: Vec<PathBuf> =
        entries.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("json"))).collect();
    paths.sort();
    for path in paths.into_iter().take(MAX_TEMPLATES) {
        let file = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let read = crate::slicer_icon::read_capped(&path, MAX_TEMPLATE_BYTES)
            .ok_or_else(|| format!("unreadable or over {} KB", MAX_TEMPLATE_BYTES >> 10))
            .and_then(|bytes| serde_json::from_slice::<Template>(&bytes).map_err(|e| e.to_string()));
        match read {
            Ok(t) => templates.push(t),
            Err(message) => problems.push(json!({ "file": file, "message": message })),
        }
    }
    Ok((templates, problems))
}

/// The templates in the order the list shows them: by machine, then each machine's default, then
/// by name.
fn ordered(mut templates: Vec<Template>) -> Vec<Template> {
    templates.sort_by_cached_key(|t| (t.machine.clone().unwrap_or_default().to_lowercase(), !t.default, t.name.to_lowercase(), t.id.clone()));
    templates
}

fn find(cmd: &str, folder: &str, id: &str) -> Result<Template> {
    let (templates, _) = read_all(cmd, folder)?;
    templates.into_iter().find(|t| t.id.eq_ignore_ascii_case(id.trim())).ok_or_else(|| bad(cmd, format!("no template {id:?} in {folder:?}")))
}

/// The library's fixtures, by id; none when the folder has no readable library.
fn library_fixtures(folder: &str) -> (Vec<FixtureDef>, Option<String>) {
    let path = Path::new(folder).join(LIBRARY_FILE);
    let Some(bytes) = crate::slicer_icon::read_capped(&path, fixture::MAX_FILE_BYTES as u64) else {
        return (Vec::new(), Some(format!("no readable {LIBRARY_FILE} in the folder")));
    };
    match fixture::read(&bytes) {
        Ok(imported) => (imported.library.fixtures, None),
        Err(e) => (Vec::new(), Some(e.to_string())),
    }
}

fn list(_s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.setup.templates";
    let r: SetupTemplatesParams = crate::schema::read(CMD, p)?;
    let (templates, problems) = read_all(CMD, &r.folder)?;
    let templates: Vec<Value> = ordered(templates)
        .into_iter()
        .filter(|t| r.machine.as_ref().is_none_or(|m| t.machine.as_deref() == Some(m.as_str())))
        .map(|t| {
            json!({
                "id": t.id,
                "name": t.name,
                "machine": t.machine,
                "default": t.default,
                "notes": t.notes,
                "fixtures": t.workholding.iter().map(|w| w.fixture.clone()).collect::<Vec<_>>(),
            })
        })
        .collect();
    Ok(json!({ "templates": templates, "problems": problems }))
}

/// What template `t` fills a new setup with: its `cam.setup.create` parameters, the same as a
/// setup's JSON, what it named that is not there (as text), and the ids of the fixtures left out.
fn fill_of(s: &Session, folder: &str, t: &Template) -> (Map<String, Value>, Value, Vec<String>, Left) {
    let mut findings = Vec::new();
    let mut missing = Vec::new();
    let mut twice = Vec::new();
    let mut params = Map::new();
    let machine = match &t.machine {
        Some(m) if super::manufacture_machines::known(s, m) => Some(m.clone()),
        Some(m) => {
            // No machine rather than a guessed one: nothing blank, and nobody posts for the wrong one.
            findings.push(format!("the template's machine, {m}, is not in the machine library: pick the machine this setup runs on"));
            Some(String::new())
        }
        None => None,
    };
    if let Some(m) = &machine {
        params.insert("machine".into(), json!(m));
    }
    let mut wcs = Map::new();
    if let (Some(z), Some(x)) = (t.z_axis, t.x_axis) {
        wcs.insert("z_axis".into(), json!(z));
        wcs.insert("x_axis".into(), json!(x));
    }
    if let Some(o) = t.offset {
        wcs.insert("offset".into(), json!(o));
    }
    if let Some((key, mut value)) = t.stock.as_ref().and_then(|st| stock_param(st, t.stock_rule.as_ref())) {
        if let (Some(off), "stock_fixed") = (t.off_center, key) {
            value["off_center"] = json!(off);
        }
        if let (Some(top), "stock_fixed") = (t.over_part, key) {
            value["top"] = json!(top);
        }
        params.insert(key.into(), value);
    }
    // Each fixture from the library as it is now; one the library lacks is left out, and so is
    // anything standing on it.
    let (library, library_note) = if t.workholding.is_empty() { (Vec::new(), None) } else { library_fixtures(folder) };
    let mut uses: Vec<FixtureUse> = Vec::new();
    for w in &t.workholding {
        let Some(def) = library.iter().find(|d| d.id == w.fixture) else {
            let why = library_note.as_deref().map_or(String::new(), |n| format!(" ({n})"));
            findings.push(format!("fixture {:?} is not in the fixture library{why}: the setup is made without it", w.fixture));
            missing.push(w.fixture.clone());
            continue;
        };
        if let Some(on) = &w.config.on
            && !uses.iter().any(|u| u.use_id() == on.fixture)
        {
            findings.push(format!("fixture {:?} stands on {:?}, which is not there: the setup is made without it", w.fixture, on.fixture));
            missing.push(w.fixture.clone());
            continue;
        }
        let known_as = if w.id.is_empty() { w.fixture.as_str() } else { w.id.as_str() };
        if uses.iter().any(|u| u.use_id() == known_as) {
            findings.push(format!("fixture {known_as:?} is in the template twice: the setup is made with the first"));
            twice.push(known_as.to_string());
            continue;
        }
        // An offset that does not exist, or one an earlier fixture already runs in, is left off
        // this fixture (said), so the setup is still made.
        let offset = match w.offset {
            Some(o) if !o.is_valid() => {
                findings.push(format!("fixture {known_as:?} names a work offset that does not exist: it is left without one"));
                None
            }
            Some(o) if uses.iter().any(|u| u.offset == Some(o)) => {
                findings.push(format!("fixture {known_as:?} has the same work offset as another fixture: it is left without one"));
                None
            }
            o => o,
        };
        let mut new = FixtureUse {
            id: w.id.clone(),
            def: def.clone(),
            config: w.config.clone(),
            at: w.at,
            offset,
            idle: w.idle,
            group: w.group.clone(),
            joined: None,
            joint: None,
            piece: None,
            jaws: None,
        };
        let jaws_on = match (&w.jaws, &w.config.jaw_set) {
            (Some(TemplateJaws { step, blank, .. }), _) if *step || blank.is_some() => {
                let made = match blank {
                    Some(sizes) => fixture::soft_blank::fit_blanks(&mut new.def, sizes),
                    None => fixture::pair::fit_step(&mut new.def),
                };
                new.config.jaw_set = made.ok();
                new.config.jaw_set.is_some()
            }
            (Some(j), _) => fixture::pair::put_on(&mut new, j.fixed.as_deref(), j.moving.as_deref()),
            (None, Some(name)) => new.def.jaw_sets.iter().any(|j| &j.name == name),
            (None, None) => true,
        };
        if !jaws_on {
            new.config.jaw_set = None;
            findings.push(format!("fixture {known_as:?} hasn't got the jaws picked in the template any more: pick them again"));
        }
        uses.push(new);
    }
    // A second or third vise with no place of its own (a VF-2SS template's three vises, G54 to
    // G56): the first holds the stock, the next stand on the table beside the one before, as Add
    // puts them, for the person to drag or type where they really stand. Never asked of anyone.
    let lib = (!folder.trim().is_empty()).then(|| Path::new(folder));
    // Ones that could not be placed: never stood beside, never taken for the holder.
    let mut unplaced: Vec<usize> = Vec::new();
    for i in 0..uses.len() {
        let seated = |u: &FixtureUse| u.def.seat.is_some() && u.config.on.is_none() && !u.idle;
        if !seated(&uses[i]) || uses[i].at.is_some() {
            continue;
        }
        // Only once an earlier vise holds the stock (no place of its own); else this one holds it.
        if !uses[..i].iter().enumerate().any(|(k, u)| seated(u) && u.at.is_none() && !unplaced.contains(&k)) {
            continue;
        }
        let Some(before) = (0..i).rev().find(|&k| seated(&uses[k]) && !unplaced.contains(&k)) else { continue };
        let beside = uses[before].use_id().to_string();
        let mut with_before = params.clone();
        let placed: Vec<&FixtureUse> = uses[..i].iter().enumerate().filter(|(k, _)| !unplaced.contains(k)).map(|(_, u)| u).collect();
        with_before.insert("workholding".into(), json!(placed));
        let found = super::manufacture_fixture_solids::table_place(s, &Value::Object(with_before), &beside, Some(&uses[i]), lib);
        let id = uses[i].use_id().to_string();
        uses[i].at = stand_beside(&id, &beside, found, &mut findings);
        if uses[i].at.is_none() {
            unplaced.push(i);
        }
    }
    if !uses.is_empty() {
        params.insert("workholding".into(), json!(uses));
    }
    let run_on: Vec<&String> = t.run_on.iter().filter(|id| uses.iter().any(|u| u.use_id() == *id)).collect();
    if !run_on.is_empty() {
        params.insert("run_on".into(), json!(run_on));
        params.insert("run_order".into(), json!(t.run_order));
    }
    // The zero on the fixtures' named places, when every place it names is there. Otherwise zero
    // is left for the job to set, and the template says which place is gone.
    let mut zero_gone = None;
    let zero_from = match t.zero_from.iter().find_map(|pick| zero_place_gone(pick, &uses)) {
        _ if t.zero_from.is_empty() => Vec::new(),
        Some(gone) => {
            findings.push(format!("the template's zero is on {gone}, which is not there: set the zero for this job"));
            zero_gone = Some(format!("{gone} is not there"));
            Vec::new()
        }
        None => t.zero_from.clone(),
    };
    let mut wcs_params = wcs.clone();
    if !zero_from.is_empty() {
        wcs_params.insert("origin_at".into(), json!({"at": "picks", "picks": zero_from}));
    }
    if !wcs_params.is_empty() {
        params.insert("wcs".into(), Value::Object(wcs_params));
    }
    let preview = json!({
        "machine": machine,
        "stock": t.stock,
        "stock_rule": t.stock_rule,
        "off_center": t.off_center,
        "over_part": t.over_part,
        "wcs": Value::Object(wcs),
        "workholding": uses,
        "run_on": run_on.iter().map(|id| json!({ "use_id": id })).collect::<Vec<_>>(),
        "run_order": t.run_order,
        "zero_from": zero_from,
    });
    (params, preview, findings, Left { fixtures: missing, twice, zero: zero_gone })
}

/// Where a template's vise `id` with no place of its own starts: on the table beside `beside`
/// where `found` says, with a finding to drag it or type where it stands. When its place can't be
/// worked out it is left with none (never guessed onto another vise or the part): placed with
/// the holder, its fixture is named not checked (red), and the finding says to place it first.
fn stand_beside(id: &str, beside: &str, found: std::result::Result<Frame, String>, findings: &mut Vec<String>) -> Option<Frame> {
    match found {
        Ok(at) => {
            findings.push(format!("fixture {id:?} stands on the table beside {beside:?}: drag it or type where it stands"));
            Some(at)
        }
        Err(why) => {
            findings.push(format!("fixture {id:?} could not be placed beside {beside:?} ({why}): place it before trusting the fixture check"));
            None
        }
    }
}

/// What a template named that the setup is made without: fixtures the library lacks, by id, and
/// why its zero on the fixtures' named places could not be set.
struct Left {
    fixtures: Vec<String>,
    /// Use ids the template names a second time.
    twice: Vec<String>,
    zero: Option<String>,
}

/// The pick inside one that sets only some axes or stands a typed distance off.
fn innermost(mut pick: &ZeroPick) -> &ZeroPick {
    while let ZeroPick::Axes { pick: inner, .. } | ZeroPick::Away { pick: inner, .. } = pick {
        pick = inner;
    }
    pick
}

/// Whether a zero pick means the same on another job: a fixture's named place, a face or hole of a
/// library fixture, or a side of the stock's or the part's box.
fn any_job_has(pick: &ZeroPick) -> bool {
    matches!(innermost(pick), ZeroPick::Datum { .. } | ZeroPick::Fixture { .. } | ZeroPick::Side { .. })
}

/// The zero a template keeps of `setup`: its picks when every one means the same on another job.
fn kept_zero(setup: &Setup) -> Option<&Vec<ZeroPick>> {
    setup.zero_from.as_ref().filter(|picks| !picks.is_empty() && picks.iter().all(any_job_has))
}

/// What a template made of `setup` leaves out, for the person saving it to be told.
#[must_use]
pub fn left_out(setup: &Setup) -> Vec<TemplateLeaves> {
    let mut out = Vec::new();
    if !setup.typed_stock().is_typed() {
        out.push(TemplateLeaves::Stock);
    } else if setup.stock_typed.is_some() {
        out.push(TemplateLeaves::StockChanges);
    }
    if !setup.fixture_bodies.is_empty() {
        out.push(TemplateLeaves::DesignFixtures);
    }
    if setup.workholding.iter().any(|u| u.joined.is_some() || u.is_on_part()) {
        out.push(TemplateLeaves::Joints);
    }
    if setup.material.is_some() || setup.material_text.is_some() {
        out.push(TemplateLeaves::Material);
    }
    if kept_zero(setup).is_none() {
        out.push(TemplateLeaves::Zero);
    }
    out
}

/// What a template's zero pick names that the filled fixtures lack, in words; `None` when it is
/// there. A pick no template keeps counts as gone.
fn zero_place_gone(pick: &ZeroPick, uses: &[FixtureUse]) -> Option<String> {
    let (fixture, datum) = match innermost(pick) {
        ZeroPick::Datum { fixture, datum } => (fixture, datum),
        ZeroPick::Side { .. } => return None,
        // Whether its model still has that face is read when the zero is.
        ZeroPick::Fixture { fixture, .. } => return (!uses.iter().any(|u| u.use_id() == fixture)).then(|| format!("fixture {fixture:?}")),
        _ => return Some("a pick that is not a fixture's named place or a side".into()),
    };
    let Some(u) = uses.iter().find(|u| u.use_id() == fixture) else {
        return Some(format!("fixture {fixture:?}"));
    };
    let there = VisePlace::of_id(datum).map_or_else(|| u.def.datums.iter().any(|d| &d.id == datum), |place| place.is_on(&u.def));
    if there { None } else { Some(format!("{datum:?} of fixture {fixture:?}")) }
}

/// A template's stock as the `cam.setup.create` parameter that makes it on a new part: sized
/// around the part by its rule, else of its fixed sizes. A body or an earlier setup's stock names
/// the job's own, so a template leaves it to the form.
fn stock_param(stock: &Stock, rule: Option<&StockRule>) -> Option<(&'static str, Value)> {
    let size = |min: &Vec3, max: &Vec3| [max[0] - min[0], max[1] - min[1], max[2] - min[2]];
    match rule {
        Some(StockRule::RelativeBox { side, top, bottom, round_to, extra }) => {
            let tenon = match stock {
                Stock::Box { tenon, .. } => *tenon,
                _ => None,
            };
            let mut v = json!({ "shape": "box", "side": side, "top": top, "bottom": bottom });
            if let Some(r) = round_to {
                v["round_to"] = json!(r);
            }
            if let Some(e) = extra {
                v["extra"] = json!(e);
            }
            if let Some(t) = tenon {
                v["tenon"] = json!(t);
            }
            Some(("stock_around", v))
        }
        Some(StockRule::RelativeCylinder { side, top, bottom, round_to }) => {
            let mut v = json!({ "shape": "cylinder", "side": side, "top": top, "bottom": bottom });
            if let Stock::Tube { inner_radius, .. } = stock {
                v["shape"] = json!("tube");
                v["inner_diameter"] = json!(2.0 * inner_radius);
            }
            if let Some(r) = round_to {
                v["round_to"] = json!(r);
            }
            Some(("stock_around", v))
        }
        None => match stock {
            Stock::Box { min, max, tenon } => {
                let mut v = json!({ "shape": "box", "size": size(min, max) });
                if let Some(t) = tenon {
                    v["tenon"] = json!(t);
                }
                Some(("stock_fixed", v))
            }
            Stock::Cylinder { radius, z_min, z_max, .. } => {
                Some(("stock_fixed", json!({ "shape": "cylinder", "diameter": 2.0 * radius, "length": z_max - z_min })))
            }
            Stock::Tube { outer_radius, inner_radius, z_min, z_max, .. } => Some((
                "stock_fixed",
                json!({ "shape": "tube", "diameter": 2.0 * outer_radius, "inner_diameter": 2.0 * inner_radius, "length": z_max - z_min }),
            )),
            Stock::Body { .. } | Stock::FromSetup { .. } => None,
        },
    }
}

fn fill(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.setup.template_params";
    let r: SetupTemplateParams = crate::schema::read(CMD, p)?;
    let t = find(CMD, &r.folder, &r.template)?;
    let (params, preview, findings, _) = fill_of(s, &r.folder, &t);
    Ok(json!({ "params": params, "preview": preview, "findings": findings }))
}

fn from_template(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.setup.from_template";
    let r: SetupFromTemplateParams = crate::schema::read(CMD, p)?;
    let t = find(CMD, &r.folder, &r.template)?;
    let (mut params, _, mut findings, mut left) = fill_of(s, &r.folder, &t);
    match r.setup {
        None | Some(Value::Null) => {}
        Some(Value::Object(over)) => {
            for (k, v) in over {
                // The work coordinates merge key by key, so an origin typed for the job keeps the
                // template's axes and offset.
                match (k.as_str(), params.get_mut("wcs"), v) {
                    ("wcs", Some(Value::Object(base)), Value::Object(w)) => {
                        // A zero typed for the job replaces the template's.
                        if w.contains_key("origin") || w.contains_key("origin_at") {
                            base.remove("origin_at");
                            left.zero = None;
                        }
                        base.extend(w);
                    }
                    (_, _, v) => {
                        // A stock typed for the job replaces the template's, whatever its form.
                        if matches!(k.as_str(), "stock" | "stock_around" | "stock_fixed") {
                            for key in ["stock", "stock_around", "stock_fixed"] {
                                params.remove(key);
                            }
                        }
                        params.insert(k, v);
                    }
                }
            }
        }
        Some(_) => return Err(bad(CMD, "`setup` must be an object of cam.setup.create parameters")),
    }
    let params = Value::Object(params);
    let picked_zero = |p: &Value| p["wcs"]["origin_at"]["at"] == "picks";
    let without_zero = |p: &Value| {
        let mut p = p.clone();
        if let Some(w) = p.get_mut("wcs").and_then(Value::as_object_mut) {
            w.remove("origin_at");
        }
        p
    };
    let first = super::manufacture::setup_create(s, &params);
    // A zero this job's stock or part can't give is left to set; everything else is kept.
    let first = match first {
        Err(e) if left.zero.is_none() && picked_zero(&params) => match super::manufacture::setup_create(s, &without_zero(&params)) {
            Ok(v) => {
                findings.push(format!("the template's zero could not be set ({e}): set the zero for this job"));
                left.zero = Some(e.to_string());
                Ok(v)
            }
            Err(_) => Err(e),
        },
        first => first,
    };
    let made = match first {
        Ok(v) => v,
        // The fixtures can't be placed on this part's stock: the setup is still made, without them.
        Err(e) if params.get("workholding").is_some() => {
            let why = e.to_string();
            let mut without = params.clone();
            if let Some(m) = without.as_object_mut() {
                m.remove("workholding");
                // The template's zero is on those fixtures: it goes with them.
                if let Some(Value::Object(w)) = m.get_mut("wcs")
                    && w.get("origin_at").is_some_and(|o| o["at"] == "picks")
                {
                    w.remove("origin_at");
                    left.zero = Some("its fixtures could not be placed".into());
                }
            }
            let v = super::manufacture::setup_create(s, &without).map_err(|_| e)?;
            findings.push(format!("the template's fixtures could not be placed ({why}): the setup is made without them"));
            v
        }
        Err(e) => return Err(e),
    };
    // The fixtures the library lacked stay on the setup, so its sheet and simulation say so until
    // they are added and the setup is placed again.
    if let Some(id) = made["setup"].as_str()
        && let Some(setup) = super::manufacture::manufacture(s).setups.iter_mut().find(|x| x.id == id)
    {
        let zero = left.zero.map(|why| SetupFinding::ZeroNotFromTemplate { why });
        let left_out = left.fixtures.into_iter().map(|fixture| SetupFinding::FixtureMissing { fixture });
        for f in left_out.chain(left.twice.into_iter().map(|fixture| SetupFinding::FixtureTwiceInTemplate { fixture })).chain(zero) {
            if !setup.findings.contains(&f) {
                setup.findings.push(f);
            }
        }
        setup.clear_settled_findings();
    }
    let mut reply = json!({ "setup": made["setup"], "findings": findings });
    if let Some(said) = made.get("offset_changed") {
        reply["offset_changed"] = said.clone();
    }
    Ok(reply)
}

/// How far the setup's stock of fixed sizes stands off the middle of its part in X and Y, and over
/// its top. `None` for any other stock, and where the part can't be measured.
fn stands_off(cmd: &str, s: &Session, setup: &Setup) -> Option<[f64; 3]> {
    if setup.stock_rule.is_some() {
        return None;
    }
    let at = match &setup.stock {
        Stock::Box { min, max, .. } => [(min[0] + max[0]) / 2.0, (min[1] + max[1]) / 2.0, max[2]],
        Stock::Cylinder { center, z_max, .. } | Stock::Tube { center, z_max, .. } => [center[0], center[1], *z_max],
        Stock::Body { .. } | Stock::FromSetup { .. } => return None,
    };
    let (lo, hi) = super::manufacture::part_bounds(cmd, s, &setup.wcs, &setup.part_bodies).ok()?;
    let part = [(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0, hi[2]];
    Some([0, 1, 2].map(|i| at[i] - part[i]).map(|v| if v.abs() > 1e-6 { v } else { 0.0 }))
}

/// The template a setup's choices make.
pub(super) fn template_of(setup: &Setup, id: String, name: String) -> Template {
    let stock = Some(setup.typed_stock()).filter(|s| s.is_typed()).cloned();
    Template {
        version: TEMPLATE_VERSION,
        id,
        name,
        machine: setup.machine.clone(),
        notes: String::new(),
        default: false,
        stock_rule: stock.as_ref().and(setup.stock_rule),
        stock,
        off_center: None,
        over_part: None,
        z_axis: Some(setup.wcs.z_axis),
        x_axis: Some(setup.wcs.x_axis),
        offset: Some(setup.wcs.offset),
        workholding: setup
            .workholding
            .iter()
            .map(|u| {
                let two = u.def.jaw_sets.iter().filter(|j| Some(&j.name) == u.config.jaw_set.as_ref()).find_map(|j| j.pair.as_ref());
                TemplateFixture {
                    fixture: u.def.id.clone(),
                    id: u.id.clone(),
                    config: FixtureConfig { jaw_set: u.config.jaw_set.clone().filter(|_| two.is_none()), ..u.config.clone() },
                    jaws: two.map(|p| TemplateJaws {
                        fixed: p.fixed.clone(),
                        moving: p.moving.clone(),
                        step: p.step.is_some(),
                        // The hard jaw each goes in place of is read off the vise again.
                        blank: p.blank.clone().map(|b| Box::new(b.map(|b| JawBlank { own: None, ..b }))),
                    }),
                    at: u.at,
                    offset: u.offset,
                    idle: u.idle,
                    group: u.group.clone(),
                    extra: Map::new(),
                }
            })
            .collect(),
        run_on: setup.run_on.iter().map(|r| r.use_id.clone()).collect(),
        run_order: setup.run_order,
        zero_from: kept_zero(setup).cloned().unwrap_or_default(),
        operations: Vec::new(),
        extra: Map::new(),
    }
}

fn save(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.setup.save_template";
    let r: SetupSaveTemplateParams = crate::schema::read(CMD, p)?;
    let name = r.name.trim();
    if name.is_empty() || name.chars().count() > solidcraft_doc::manufacture::MAX_NAME_CHARS {
        return Err(bad(CMD, "`name` must be 1 to 200 characters"));
    }
    let id = template_id(r.id.as_deref().unwrap_or(name))
        .ok_or_else(|| bad(CMD, format!("`id`: use letters and digits (up to {MAX_ID_CHARS}), with - between words")))?;
    let setup = s.doc.manufacture.setups.iter().find(|x| x.id == r.setup).ok_or_else(|| bad(CMD, format!("no setup {:?}", r.setup)))?;
    let mut leaves = left_out(setup);
    let mut template = template_of(setup, id.clone(), name.to_string());
    match stands_off(CMD, s, setup) {
        Some([x, y, top]) => {
            template.off_center = (x != 0.0 || y != 0.0).then_some([x, y]);
            template.over_part = (top != 0.0).then_some(top);
        }
        None if template.stock.is_some() && template.stock_rule.is_none() => leaves.push(TemplateLeaves::StockPlace),
        None => {}
    }
    template.notes = r.notes.unwrap_or_default().trim().to_string();
    template.default = r.default;
    let dir = templates_dir(CMD, &r.folder)?;
    // Ids are one file each, whatever their case (a shared Windows folder folds case).
    let (existing, _) = read_all(CMD, &r.folder)?;
    let old = existing.into_iter().find(|t| t.id.eq_ignore_ascii_case(&id));
    let replaced = old.is_some();
    if let Some(old) = old {
        if !r.replace {
            return Err(bad(CMD, format!("there is already a template {id:?} ({}); tick Replace to write over it", old.name)));
        }
        if old.version > TEMPLATE_VERSION {
            return Err(bad(CMD, format!("template {id:?} was saved by a newer SolidCraft: save it under another name")));
        }
        // What a newer build wrote stays.
        template.extra = old.extra;
        template.operations = old.operations;
    }
    let text = serde_json::to_string_pretty(&template).map_err(|e| bad(CMD, e.to_string()))?;
    std::fs::create_dir_all(&dir).map_err(|e| bad(CMD, format!("can't make {dir:?}: {e}")))?;
    // Write the new file aside first, then remove a file whose name differs only in case, then
    // put the new one in place in one step. A failed write leaves the old template as it was.
    let path = dir.join(format!("{id}.json"));
    let temp = dir.join(format!(".{id}.json.{}.tmp", std::process::id()));
    std::fs::write(&temp, text.as_bytes()).map_err(|e| {
        let _ = std::fs::remove_file(&temp);
        bad(CMD, format!("can't write {temp:?}: {e}"))
    })?;
    let mut removed = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for e in entries.flatten() {
            let n = e.file_name().to_string_lossy().into_owned();
            if n.eq_ignore_ascii_case(&format!("{id}.json")) && n != format!("{id}.json") && std::fs::remove_file(e.path()).is_ok() {
                removed.push(n);
            }
        }
    }
    std::fs::rename(&temp, &path).map_err(|e| {
        let _ = std::fs::remove_file(&temp);
        let lost = if removed.is_empty() {
            String::new()
        } else {
            format!("; the old template file {} was already removed, so save again to put it back", removed.join(", "))
        };
        bad(CMD, format!("can't write {path:?}: {e}{lost}"))
    })?;
    Ok(json!({ "template": id, "replaced": replaced, "left_out": leaves }))
}

#[cfg(test)]
#[path = "manufacture_templates_tests.rs"]
mod tests;
