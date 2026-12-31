//! Setups: where the part sits on the machine, the stock around it and the work coordinate system.

use serde::{Deserialize, Serialize};

use crate::{SetupFinding, Vec3};

/// A library fixture of a setup shown in the design: its use (by [`crate::FixtureUse::use_id`])
/// and the design component, linked to one of its model files, that holds its bodies. A fitted
/// jaw set drawn in its own file has a link of its own.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FixtureLink {
    #[serde(rename = "use")]
    pub use_id: String,
    pub component: u64,
    /// The jaw set whose own model (`JawSet::model`) the component links; `None`: the fixture's
    /// model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jaw_set: Option<String>,
    /// The component's placements that show this use, each one group of bodies that move
    /// together (the base and fixed jaw, the moving jaw), placed by the setup. Empty in a link
    /// that records only which component is workholding.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub occurrences: Vec<u64>,
}

/// One setup (one clamping of the part). Its name carries the shop's `OP<n>` so setup sheets and
/// ProShop's Work Order ops line up.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Setup {
    pub id: String,
    pub name: String,
    /// The ProShop op number this setup belongs to (the `<n>` of `OP<n>`), when known.
    pub op_number: Option<u32>,
    /// Id of the machine in the document's machine list.
    pub machine: Option<String>,
    pub wcs: Wcs,
    /// The picks `wcs.origin` was made from (faces, edges, axes and corners on the part, the stock
    /// or a fixture), kept so they can be solved again and compared. `None`: zero was set another
    /// way. Every reader reads `wcs.origin`, never this, and nothing moves a zero from it by
    /// itself: when the picks solve somewhere else, or one no longer resolves, the setup's zero
    /// counts as not checked until a person re-pins it or removes the picks. A command that sets
    /// or moves zero another way clears this in the same step (or is refused), so a stored
    /// origin and picks that disagree are never saved together.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zero_from: Option<Vec<crate::ZeroPick>>,
    /// The id of the setup that makes this one's stock: the dovetail pre-op (OP 40) that cuts the
    /// tenon this setup is held by. This setup's own `stock` (the box and its tenon) stays the one
    /// every reader reads; the link only says where it comes from, so a pre-op that no longer
    /// matches, or is gone, is said on both setups ([`crate::pre_op_findings`]). Cleared when that
    /// setup is deleted. Decided 2026-12-09 (Verify Vera, plan "Dovetail pre-op OP 40").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub made_by: Option<String>,
    /// Where this setup's work offset (`wcs.offset`) sits on the machine: the values its register
    /// holds. `None` (the default): not known, so a check of the posted program against the
    /// machine's travel can only say the window each offset must be set in. Readers read
    /// [`OffsetPlace::at`]; nothing asks a person for it, and nothing guesses one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset_place: Option<OffsetPlace>,
    /// More vises this setup runs in, each cutting its own copy of the setup's stock and part
    /// with the same operations (several parts per run; plan "Several parts per run",
    /// 2026-12-21). The vise holding the stock ([`crate::holding_use`]) always runs first, in
    /// `wcs.offset`, and is never listed; each entry names another vise of `workholding` by use
    /// id and runs in that vise's own [`crate::FixtureUse::offset`]. Empty (the default): the
    /// setup runs once, as it always did. Readers read [`Setup::runs`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub run_on: Vec<RunOn>,
    /// The order a setup with more than one run is cut in. Unused when `run_on` is empty.
    #[serde(default, skip_serializing_if = "RunOrder::is_by_tool")]
    pub run_order: RunOrder,
    pub stock: Stock,
    /// How `stock` was sized, so it can be sized again when the part changes and the setup form
    /// reopens as it was made. `None`: the stock is fixed as stored. Readers of the stock read
    /// `stock`, never this.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stock_rule: Option<StockRule>,
    /// The component of the design that is this stock, when it is not a body picked there or what
    /// an earlier setup left (George, 2026-12-27: "And the stock"). `None`: a setup from before, or
    /// one whose stock could not be made. Readers of the stock read `stock`, never this.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stock_piece: Option<crate::DesignPiece>,
    /// The stock as it was typed or sized here, while `stock` is the body a person made of it in
    /// Design. `None`: nobody changed it. Set and cleared by [`Setup::change_stock`] only, together
    /// with `stock`; read by [`Setup::typed_stock`] and [`Setup::named_stock`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stock_typed: Option<TypedStock>,
    /// The id of the setup this one was copied from for another machine: the same op, on its own
    /// machine (George, 2026-12-27: "a new version of the op for that machine"). A copy of a copy
    /// names the first one. It stays when that one is deleted, so a copy never turns into the first.
    /// `None`: not a copy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copy_of: Option<String>,
    /// Bodies of the design that are fixtures (vise jaws, plates); used for collision checks. When
    /// `workholding` is also set, it decides placement and the setup sheet, and these are extra
    /// obstacles.
    pub fixture_bodies: Vec<String>,
    /// Fixtures from the fixture library and how they are set up, placed around the stock.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub workholding: Vec<crate::FixtureUse>,
    /// Library fixtures of this setup shown in the design (plan "Library fixtures linked into
    /// Design", 2026-12-21): each names its use and the design component that shows it. While that
    /// component is linked to the library file, the setup places it and every reader keeps reading
    /// the placement ([`crate::FixtureUse`] through `cam_fixture::place`); once its link is broken
    /// (edited in Design, the job's own copy) its bodies are read from the design instead. Its
    /// bodies are workholding: never the part, never in an export, a mass or a part's drawing.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fixture_links: Vec<FixtureLink>,
    /// How far every toolpath of this setup keeps off its fixtures, unless an operation sets its
    /// own. `None`: the shop's default ([`crate::FixtureAvoid::DEFAULT`]). Readers read
    /// [`crate::FixtureAvoid::of`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fixture_avoid: Option<crate::FixtureAvoid>,
    /// Bodies of the design that are the part to cut.
    pub part_bodies: Vec<String>,
    pub operations: Vec<crate::Operation>,
    /// The work material: the id of a material in the shop's materials file (`cam-library`'s
    /// `materials`), which starting feeds and speeds are worked out for. `None`: not chosen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub material: Option<String>,
    /// The material as the job states it (ProShop's Part Stock Material and Grade), kept as
    /// written for the setup sheet even when no material in the file matches it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub material_text: Option<String>,
    /// What a person should know about how the setup was made, for causes nothing can see again
    /// later (a template's fixture the library did not have). Findings that placing the fixtures
    /// works out each time (a shallow grip) are not kept here. Cleared when the cause goes away
    /// ([`Setup::clear_settled_findings`]); the setup sheet and the simulation summary show them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub findings: Vec<crate::SetupFinding>,
}

/// The typed stock of a setup whose stock was changed in Design ([`Setup::stock_typed`]).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TypedStock {
    /// The whole of it, in the setup's WCS.
    pub stock: Stock,
    /// Whether the changed stock has metal outside this one, or nobody could tell.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub added: bool,
}

impl TypedStock {
    /// The typed kind of stock with the reach of the box `(min, max)` in the WCS
    /// ([`Setup::named_stock`]).
    pub fn reaching(&self, (min, max): (Vec3, Vec3)) -> Option<Stock> {
        let ([.., z_min], [.., z_max]) = (min, max);
        Some(match self.stock {
            Stock::Box { .. } => Stock::Box { min, max, tenon: None },
            Stock::Cylinder { center, radius, .. } => Stock::Cylinder { center, radius, z_min, z_max },
            Stock::Tube { center, outer_radius, inner_radius, .. } => Stock::Tube { center, outer_radius, inner_radius, z_min, z_max },
            _ => return None,
        })
    }
}

/// A change of a setup's stock ([`Setup::change_stock`]).
#[derive(Clone, Debug, PartialEq)]
pub enum StockChange {
    /// A person changed the typed stock in Design: it is `bodies` now, on `tenon` where that is as
    /// it was, and `added` has [`TypedStock::added`].
    InDesign { bodies: Vec<String>, tenon: Option<crate::Tenon>, added: bool },
    /// Back to the stock as typed.
    AsTyped,
    /// The typed stock in the setup's new axes. The one changed in Design stands where it did.
    Turned(Stock),
    /// Another stock was given in the setup. A typed size goes under a stock changed in Design,
    /// which stays the stock; a body or an earlier setup's result takes its place.
    Given(Stock),
}

impl Setup {
    /// The one place that sets or clears [`Setup::stock_typed`], and `stock` with it.
    pub fn change_stock(&mut self, change: StockChange) {
        match change {
            StockChange::InDesign { bodies, tenon, added } => {
                let mut bodies = bodies.into_iter();
                let Some(body) = bodies.next() else { return };
                let changed = Stock::Body { body, also: bodies.collect(), tenon };
                let was = std::mem::replace(&mut self.stock, changed);
                let stock = self.stock_typed.take().map_or(was, |t| t.stock);
                self.stock_typed = Some(TypedStock { stock, added });
            }
            StockChange::AsTyped => {
                if let Some(typed) = self.stock_typed.take() {
                    self.stock = typed.stock;
                }
            }
            StockChange::Turned(stock) => {
                if let Stock::Body { tenon: tenon @ Some(_), .. } = &mut self.stock {
                    *tenon = stock.tenon().copied();
                }
                *self.typed_stock_mut() = stock;
            }
            // The same bodies picked over again.
            StockChange::Given(stock) if self.stock_typed.is_some() && stock.bodies() == self.stock.bodies() => {}
            StockChange::Given(stock) => match &mut self.stock_typed {
                Some(typed) if stock.is_typed() => typed.stock = stock,
                _ => {
                    self.stock_typed = None;
                    self.stock = stock;
                }
            },
        }
    }

    /// The stock as typed or sized in the setup: `stock`, unless that was changed in Design.
    pub fn typed_stock(&self) -> &Stock {
        self.stock_typed.as_ref().map_or(&self.stock, |t| &t.stock)
    }

    /// [`Setup::typed_stock`], to size or move it.
    pub fn typed_stock_mut(&mut self) -> &mut Stock {
        self.stock_typed.as_mut().map_or(&mut self.stock, |t| &mut t.stock)
    }

    /// The typed kind of a stock changed in Design with the reach of the changed one, whose box in
    /// the WCS is `(min, max)`: what "+z" or a round stock's middle means on it. Only for finding a
    /// place by its name, never for a check of metal. `None` for any other stock.
    pub fn named_stock(&self, held: (Vec3, Vec3)) -> Option<Stock> {
        self.stock_typed.as_ref()?.reaching(held)
    }

    /// A shape that holds all the metal of a stock changed in Design, whose box in the WCS is `held`:
    /// round while nothing was added to a round one, else the box. `None` for any other stock.
    pub fn shape_round_changed(&self, held: (Vec3, Vec3)) -> Option<Stock> {
        let typed = self.stock_typed.as_ref()?;
        if typed.added { Some(Stock::Box { min: held.0, max: held.1, tenon: None }) } else { self.named_stock(held) }
    }

    /// The setup carried along with its part when the part moves by `t` in the design (a print's
    /// zero, George 2026-12-21): zero moves with the part, so everything stored in the WCS (the
    /// stock box, fixtures placed on the table, every operation's heights and places, the work
    /// offset's place on the machine) means the same place on the part as before and is left as
    /// it is; what is stored in design coordinates (saw cuts, a contour's picked entry, picked tab
    /// spots) moves by `t`. The bodies it names (a picked stock body, design fixture bodies) are
    /// the caller's to move. Never refuses.
    pub fn carry_with_part(&mut self, t: Vec3) {
        let add = |p: &mut Vec3| {
            for (a, d) in p.iter_mut().zip(t) {
                *a += d;
            }
        };
        add(&mut self.wcs.origin);
        if let Stock::FromSetup { cuts, .. } = &mut self.stock {
            cuts.iter_mut().for_each(|c| add(&mut c.point));
        }
        for op in &mut self.operations {
            if let crate::OperationKind::ThreeAxis(crate::Strategy::Contour2d { entry, tabs, .. }) = &mut op.kind {
                if let Some(e) = entry {
                    add(e);
                }
                if let Some(crate::Tabs { placement: crate::TabPlacement::At { points }, .. }) = tabs {
                    points.iter_mut().for_each(add);
                }
            }
        }
    }

    /// The runs this setup cuts: its own first, always (the holding vise, in `wcs.offset`), then
    /// each listed vise in its own offset, in the order [`Setup::run_on`] gives them. Readers cut
    /// these and never read `run_on` itself. A listed vise that can't run (see
    /// [`Setup::run_findings`]) or that a stored [`SetupFinding::RunLeftOut`] names is left out,
    /// never refused (George's go-through rule; Verify Vera, plan #608). The holding vise listed
    /// again changes nothing: it is run 1 either way.
    #[must_use]
    pub fn runs(&self) -> Vec<Run> {
        let own = crate::holding_use(&self.workholding).map_or(String::new(), |u| u.use_id().to_string());
        let mut runs = vec![Run { use_id: own, offset: self.wcs.offset }];
        for (i, r) in self.run_on.iter().enumerate() {
            let stored = self.findings.iter().any(|f| matches!(f, SetupFinding::RunLeftOut { fixture, .. } if *fixture == r.use_id));
            if stored || self.run_problem(i).is_some() || runs.iter().any(|x| x.use_id == r.use_id) {
                continue;
            }
            if let Some(offset) = self.workholding.iter().find(|u| u.use_id() == r.use_id).and_then(|u| u.offset) {
                runs.push(Run { use_id: r.use_id.clone(), offset });
            }
        }
        runs
    }

    /// One red [`SetupFinding::RunLeftOut`] for each listed vise that can't run, in shop words.
    /// Worked out each time, never stored; a vise turned from the holding one needs the fixtures
    /// placed, so the document stores that one (`solidcraft_doc::manufacture::refresh_run_findings`).
    #[must_use]
    pub fn run_findings(&self) -> Vec<SetupFinding> {
        (0..self.run_on.len())
            .filter_map(|i| Some(SetupFinding::RunLeftOut { fixture: self.run_on.get(i)?.use_id.clone(), why: self.run_problem(i)? }))
            .chain(self.joined_to_first_part())
            .collect()
    }

    /// The fixtures joined to the part when it runs in other vises too: only the first part has them.
    fn joined_to_first_part(&self) -> impl Iterator<Item = SetupFinding> + '_ {
        let holder = crate::holding_use(&self.workholding).map(crate::FixtureUse::use_id);
        let runs_elsewhere = self.run_on.iter().any(|r| holder.is_some_and(|h| h != r.use_id));
        let on_part = self.workholding.iter().filter(move |u| runs_elsewhere && u.is_on_part());
        on_part.map(|u| SetupFinding::JointOnFirstPart { fixture: u.use_id().to_string() })
    }

    /// Why `run_on[i]` can't run, if it can't: the vise is gone, listed before, has no work offset
    /// or one another run uses, isn't standing empty at a place (on the table or on a riser), or
    /// isn't the same vise set up the same way as the one holding the stock; or the stock is held by
    /// two vises. The holding vise listed again is no problem.
    #[must_use]
    pub fn run_problem(&self, i: usize) -> Option<String> {
        let r = self.run_on.get(i)?;
        let name = &r.use_id;
        let Some(holder) = crate::holding_use(&self.workholding) else {
            return Some(format!("{name} is left out: no vise holds the stock, so there is no part to copy"));
        };
        if holder.use_id() == name {
            return None;
        }
        let Some(u) = self.workholding.iter().find(|u| u.use_id() == name) else {
            return Some(format!("{name} is left out: the setup has no such vise"));
        };
        if self.run_on.get(..i).is_some_and(|before| before.iter().any(|o| &o.use_id == name)) {
            return Some(format!("{name} is listed twice; it runs once"));
        }
        let Some(offset) = u.offset else {
            return Some(format!("{name} is left out: it has no work offset"));
        };
        let earlier = self.run_on.get(..i).unwrap_or_default().iter().filter(|o| o.use_id != holder.use_id());
        let taken = offset == self.wcs.offset
            || earlier.filter_map(|o| self.workholding.iter().find(|w| w.use_id() == o.use_id)).any(|w| w.offset == Some(offset));
        if taken {
            return Some(format!("{name} is left out: another vise already runs in {}", offset.name()));
        }
        if self.workholding.iter().any(|w| w.joined.is_some() && !w.idle && w.at.is_none() && w.use_id() != holder.use_id()) {
            return Some(format!("{name} is left out: more than one vise holds the part, and one vise can't hold the copy the same way"));
        }
        if u.def.seat.is_none() || !(u.at.is_some() || u.idle && u.config.on.is_some()) {
            return Some(format!("{name} is left out: it must stand empty, with a place on the table"));
        }
        // What each stands on, and the name its choice is saved under, don't change how it holds.
        // Nor does what its soft jaws were last cut to: the holding vise's are the ones used.
        let held = |c: &crate::FixtureConfig| crate::FixtureConfig {
            on: None,
            name: String::new(),
            cut: c.cut.map(|cut| crate::JawCut { to: None, ..cut }),
            ..c.clone()
        };
        if u.def.id != holder.def.id || held(&u.config) != held(&holder.config) {
            return Some(format!("{name} is left out: it must be the same vise, set up the same way, as {}", holder.use_id()));
        }
        // A change made in the design to one of them, or a component that can't be read, holds the part
        // another way; the same change to both does not.
        let shape = |w: &crate::FixtureUse, p: &Option<crate::DesignPiece>| match p.as_ref().and_then(|p| p.read.as_ref()) {
            Some(crate::PieceRead::Read { edited: true, .. }) => Some((w.def.model.sha256.clone(), Vec::new())),
            Some(crate::PieceRead::Jaws { edited: true, model }) => Some((model.sha256.clone(), Vec::new())),
            Some(crate::PieceRead::FromFile { changed }) if !changed.is_empty() => Some((String::new(), changed.clone())),
            Some(crate::PieceRead::Lost { .. }) => Some((format!("lost:{}", w.use_id()), Vec::new())),
            _ => None,
        };
        let (of_u, of_holder) = (shape(u, &u.piece), shape(holder, &holder.piece));
        if of_u != of_holder {
            return Some(format!("{name} is left out: it or {} was changed in the design, so they are not alike", holder.use_id()));
        }
        // Neither changed here, but picked before and after its file in the library was.
        let from_library = |w: &crate::FixtureUse| match w.piece.as_ref().and_then(|p| p.read.as_ref()) {
            Some(crate::PieceRead::Read { model, .. }) => model.sha256.clone(),
            _ => w.def.model.sha256.clone(),
        };
        if of_u.is_none() && from_library(u) != from_library(holder) {
            return Some(format!(
                "{name} is left out: its model in the library changed after it or {} was picked. Pick that vise again",
                holder.use_id()
            ));
        }
        if shape(u, &u.jaws) != shape(holder, &holder.jaws) {
            return Some(format!(
                "{name} is left out: the soft jaws of it or {} were changed in the design. Press Cut the jaws again to run it in both",
                holder.use_id()
            ));
        }
        None
    }

    /// Sets every vise the setup also runs in up as the one holding the stock is: the same jaws,
    /// opening, grip, parallels and turn, so its copy sits as the part does. What each stands on
    /// and its place stay its own. One of another kind, or not standing empty, is left as it is
    /// ([`Setup::run_problem`] says why it can't run).
    pub fn hold_alike(&mut self) {
        let Some(holder) = crate::holding_use(&self.workholding).cloned() else { return };
        for u in &mut self.workholding {
            let runs = self.run_on.iter().any(|r| r.use_id == u.use_id());
            let empty = u.at.is_some() || u.idle;
            if runs && empty && u.use_id() != holder.use_id() && u.def.id == holder.def.id {
                let own = (u.config.on.take(), std::mem::take(&mut u.config.name));
                u.config = crate::FixtureConfig { on: own.0, name: own.1, ..holder.config.clone() };
                // Two different jaws are a jaw set of the holder's own copy, which the config names.
                u.def.jaw_sets.retain(|j| j.pair.is_none());
                u.def.jaw_sets.extend(holder.def.jaw_sets.iter().filter(|j| j.pair.is_some()).cloned());
            }
        }
    }

    /// Keeps the operations where they were on the part after zero moved from `old` to this
    /// setup's WCS (Bench Ben, on #56: a pocket stored 0 to -0.200 below a top-of-stock zero would
    /// otherwise cut into the vise once zero moved to the stock bottom). Every height and point an
    /// operation stores in the WCS moves by the same amount, and so does each fixture placed on the
    /// table.
    ///
    /// Never refuses for the operations (George, 2026-12-09: "i should be able to change
    /// anything"): a turn of the axes leaves every operation's stored numbers as they are, and a
    /// move leaves alone an operation holding something this cannot carry over (toolpath edits,
    /// an imported or multi-axis toolpath). Each operation left so is named in one
    /// [`crate::SetupFinding::OperationsNotFollowed`] warning; heights measured from the part or
    /// stock are measured again by the engine either way. The work offset's place on the machine
    /// ([`Setup::offset_place`]) moves with zero, and a turn clears it. The only errors are a
    /// zero that is not a usable point and a moved offset place past its limit, and nothing
    /// changes then. The other vises' offset places ([`Setup::run_on`]) move and clear the same way.
    pub fn follow_moved_zero(&mut self, old: &Wcs) -> Result<(), String> {
        if !same_axes(old, &self.wcs) {
            let ids: Vec<String> = self.operations.iter().map(|o| o.id.clone()).collect();
            self.note_not_followed(ids, "the setup was turned: their heights and places are still the old ones".into());
            // The part sits another way on the table: the old register values no longer place
            // this zero.
            self.offset_place = None;
            for r in &mut self.run_on {
                r.offset_place = None;
            }
            return Ok(());
        }
        let d = zero_move(old, &self.wcs)?;
        if d.iter().all(|v| *v == 0.0) {
            return Ok(());
        }
        // The part stays where it is on the table, so the register moves with zero.
        let place = match &self.offset_place {
            Some(p) => Some(p.moved(d)?),
            None => None,
        };
        // Each other vise's register moves the same way: its copy of zero sits as far from its
        // vise as this one does from the holding vise.
        let mut runs = Vec::with_capacity(self.run_on.len());
        for r in &self.run_on {
            runs.push(match &r.offset_place {
                Some(p) => Some(p.moved(d)?),
                None => None,
            });
        }
        self.offset_place = place;
        for (r, p) in self.run_on.iter_mut().zip(runs) {
            r.offset_place = p;
        }
        let mut left = Vec::new();
        let mut why = None;
        for op in &mut self.operations {
            let mut moved = op.clone();
            match shift_operation(&mut moved, d, "check it") {
                Ok(()) => *op = moved,
                Err(e) => {
                    left.push(op.id.clone());
                    why.get_or_insert(e);
                }
            }
        }
        if let Some(why) = why {
            self.note_not_followed(left, why);
        }
        for u in &mut self.workholding {
            if let Some(at) = &mut u.at {
                at.origin = [at.origin[0] - d[0], at.origin[1] - d[1], at.origin[2] - d[2]];
            }
            if let Some(j) = &mut u.joined {
                j.at = [j.at[0] - d[0], j.at[1] - d[1], j.at[2] - d[2]];
            }
            if let Some(j) = u.joint.as_mut().filter(|j| j.to.is_some()) {
                j.target.origin = [j.target.origin[0] - d[0], j.target.origin[1] - d[1], j.target.origin[2] - d[2]];
            }
        }
        Ok(())
    }

    /// Adds `operations` (ids) to this setup's [`crate::SetupFinding::OperationsNotFollowed`]
    /// warning, making it when there is none; `why` is the latest reason.
    pub fn note_not_followed(&mut self, operations: Vec<String>, why: String) {
        if operations.is_empty() {
            return;
        }
        for f in &mut self.findings {
            if let crate::SetupFinding::OperationsNotFollowed { operations: had, why: old } = f {
                for id in operations {
                    if !had.contains(&id) {
                        had.push(id);
                    }
                }
                *old = why;
                return;
            }
        }
        self.findings.push(crate::SetupFinding::OperationsNotFollowed { operations, why });
    }

    /// Takes operation `id` off the [`crate::SetupFinding::OperationsNotFollowed`] warning (it was
    /// saved again, so the programmer has looked at it), dropping the warning once it names none.
    pub fn operation_checked(&mut self, id: &str) {
        for f in &mut self.findings {
            if let crate::SetupFinding::OperationsNotFollowed { operations, .. } = f {
                operations.retain(|o| o != id);
            }
        }
        self.findings.retain(|f| !matches!(f, crate::SetupFinding::OperationsNotFollowed { operations, .. } if operations.is_empty()));
    }

    /// Drops the findings whose cause is gone: a missing fixture once the setup's workholding
    /// holds a fixture with that id (it was added to the library and the setup placed again), a
    /// zero the template could not set once the setup's zero comes from picks, a hand change that
    /// did not come along once the setup no longer has that copy. Kinds this build does not know
    /// are kept.
    pub fn clear_settled_findings(&mut self) {
        let ops: Vec<String> = self.operations.iter().map(|o| o.id.clone()).collect();
        for f in &mut self.findings {
            if let crate::SetupFinding::OperationsNotFollowed { operations, .. } = f {
                operations.retain(|o| ops.contains(o));
            }
        }
        let workholding = &self.workholding;
        let picked = self.zero_from.as_ref().is_some_and(|z| !z.is_empty());
        self.findings.retain(|f| match f {
            crate::SetupFinding::FixtureMissing { fixture } => !workholding.iter().any(|u| u.def.id == *fixture),
            crate::SetupFinding::FixtureTwiceInTemplate { fixture } => workholding
                .iter()
                .find(|u| u.use_id() == fixture)
                .is_some_and(|kept| workholding.iter().filter(|u| u.def.id == kept.def.id).count() < 2),
            crate::SetupFinding::ZeroNotFromTemplate { .. } => !picked,
            crate::SetupFinding::PieceNotCopied { fixture, component, .. } => workholding.iter().any(|u| {
                u.use_id() == fixture && component.is_none_or(|c| u.piece.iter().chain(&u.jaws).any(|p| p.component == c))
            }),
            crate::SetupFinding::OperationsNotFollowed { operations, .. } => !operations.is_empty(),
            _ => true,
        });
    }
}

/// A work coordinate system: an origin and orientation in the design, and its offset register.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Wcs {
    pub origin: Vec3,
    /// Unit X and Z axes of the WCS in design coordinates (Y = Z x X).
    pub x_axis: Vec3,
    pub z_axis: Vec3,
    /// The work offset register the post calls.
    pub offset: WorkOffset,
}

/// The stock the setup starts from.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Stock {
    /// A box in WCS coordinates, with a dovetail tenon on its bottom when the blank has one.
    Box {
        min: Vec3,
        max: Vec3,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tenon: Option<crate::Tenon>,
    },
    /// A cylinder along the WCS Z axis.
    Cylinder { center: Vec3, radius: f64, z_min: f64, z_max: f64 },
    /// A tube along the WCS Z axis: material between the two radii (`0 < inner_radius <
    /// outer_radius`).
    Tube { center: Vec3, outer_radius: f64, inner_radius: f64, z_min: f64, z_max: f64 },
    /// Bodies of the design taken together as one stock: a casting, a blank and its tabs, a
    /// weldment, or the previous setup's result.
    Body {
        body: String,
        /// The other bodies of the stock, when it is more than `body` alone. A component picked
        /// as the stock is saved as its bodies.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        also: Vec<String>,
        /// The dovetail tenon of a typed blank that was changed in Design and still stands on it.
        /// Written by [`Setup::change_stock`] only: a picked body has none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tenon: Option<crate::Tenon>,
    },
    /// What the named earlier setup left behind, from simulation, less any saw cuts made by hand
    /// between the two setups.
    FromSetup {
        setup: String,
        /// Cuts made off the machine (a saw cut by hand) after the earlier setup and before this
        /// one, in order. Older designs have none.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        cuts: Vec<SawCut>,
        /// The dovetail tenon the part still stands on, when the earlier setup's stock had one and
        /// this setup has the part the same way up and round: its fixture holds it by the same
        /// tenon. Worked out from the earlier setup, never typed ([`Stock::tenon`] reads it).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tenon: Option<crate::Tenon>,
    },
}

impl Stock {
    /// The design bodies a [`Stock::Body`] is made of, in the order saved; empty for any other
    /// stock.
    pub fn bodies(&self) -> Vec<String> {
        match self {
            Stock::Body { body, also, .. } => std::iter::once(body).chain(also).cloned().collect(),
            _ => Vec::new(),
        }
    }

    /// Whether it is a shape typed or sized in the setup, not a body or what an earlier one left.
    pub fn is_typed(&self) -> bool {
        matches!(self, Stock::Box { .. } | Stock::Cylinder { .. } | Stock::Tube { .. })
    }

    /// The dovetail tenon on the bottom of the stock: a box's own (also once that was changed in
    /// Design), or the one an earlier setup's result still stands on.
    pub fn tenon(&self) -> Option<&crate::Tenon> {
        match self {
            Stock::Box { tenon, .. } | Stock::Body { tenon, .. } | Stock::FromSetup { tenon, .. } => tenon.as_ref(),
            _ => None,
        }
    }

    /// What the solid of a [`Stock::Body`] goes by in the simulation: the body's name, or every
    /// name on its own line when there are several (two setups may share one body of many).
    /// `None` for any other stock.
    pub fn solid_name(&self) -> Option<String> {
        matches!(self, Stock::Body { .. }).then(|| self.bodies().join("\n"))
    }
}

/// A cut made by hand off the machine: everything on the `normal` side of the plane through
/// `point` is taken away (the offcut); the rest is the stock the next setup gets. Design
/// coordinates, mm; `normal` need not be unit but must not be zero.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SawCut {
    pub point: Vec3,
    pub normal: Vec3,
    /// What the machinist is told, printed with the step on the setup sheet ("band saw, leave
    /// 0.050"). Empty: nothing extra.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
}

/// How the setup form sized a setup's stock from its part bodies, so the form reopens as it was
/// made and its "update stock" can size it again. `Setup.stock` is the stock; every reader ignores
/// this. All lengths mm, offsets finite and at least 0.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StockRule {
    /// A box around the part bodies' exact bounds in the WCS: `side` added on X and Y, `top`
    /// above, `bottom` below; each size rounded up to a whole `round_to` when set. `extra` is more
    /// on one side only, in X and Y: above 0 on the plus side, below 0 on the minus side.
    RelativeBox {
        side: f64,
        top: f64,
        bottom: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        round_to: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        extra: Option<[f64; 2]>,
    },
    /// A cylinder (or a tube, which keeps its inner radius) along the WCS Z about the centre of
    /// the bounds in X and Y: radius half the bounds' XY diagonal plus `side`, `top` above,
    /// `bottom` below; the diameter and length rounded up to a whole `round_to` when set.
    RelativeCylinder {
        side: f64,
        top: f64,
        bottom: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        round_to: Option<f64>,
    },
}

impl StockRule {
    /// The stock this rule makes around `bounds` (`[min, max]` of the part bodies in the WCS,
    /// mm): centred on them in X and Y, its top `top` above theirs, any rounding added evenly on
    /// the sides and below. A cylinder's radius is half the bounds' XY diagonal plus `side`.
    /// `inner` is a tube's inner radius (a cylinder without one; a box ignores it), `tenon` a
    /// dovetail blank's tenon (a box only). Plain maths on values; bad input is refused with
    /// the reason, never a panic.
    pub fn stock_around(&self, bounds: ([f64; 3], [f64; 3]), inner: Option<f64>, tenon: Option<crate::Tenon>) -> Result<Stock, String> {
        let (min, max) = bounds;
        if min.iter().chain(&max).any(|v| !v.is_finite()) || (0..3).any(|i| min[i] > max[i]) {
            return Err("the part's bounds are not a box: each min must be finite and at most its max".into());
        }
        let (side, top, bottom, round_to) = match *self {
            StockRule::RelativeBox { side, top, bottom, round_to, .. } | StockRule::RelativeCylinder { side, top, bottom, round_to } => {
                (side, top, bottom, round_to)
            }
        };
        if [side, top, bottom].iter().any(|v| !v.is_finite() || *v < 0.0) {
            return Err("side, top and bottom must be finite and at least 0".into());
        }
        if round_to.is_some_and(|r| !r.is_finite() || r <= 0.0) {
            return Err("round_to must be a finite number above 0".into());
        }
        let (cx, cy) = ((min[0] + max[0]) / 2.0, (min[1] + max[1]) / 2.0);
        let z_max = max[2] + top;
        let z_min = z_max - round_up(z_max - (min[2] - bottom), round_to);
        match self {
            StockRule::RelativeBox { extra, .. } => {
                let [ex, ey] = extra.unwrap_or_default();
                if !(ex.is_finite() && ey.is_finite()) {
                    return Err("extra must be finite".into());
                }
                let w = round_up(max[0] - min[0] + 2.0 * side + ex.abs(), round_to);
                let d = round_up(max[1] - min[1] + 2.0 * side + ey.abs(), round_to);
                let (cx, cy) = (cx + ex / 2.0, cy + ey / 2.0);
                Ok(Stock::Box { min: [cx - w / 2.0, cy - d / 2.0, z_min], max: [cx + w / 2.0, cy + d / 2.0, z_max], tenon })
            }
            StockRule::RelativeCylinder { .. } => {
                if tenon.is_some() {
                    return Err("a tenon is only for a box".into());
                }
                let (hx, hy) = ((max[0] - min[0]) / 2.0, (max[1] - min[1]) / 2.0);
                let reach = (hx * hx + hy * hy).sqrt();
                let radius = round_up(2.0 * (reach + side), round_to) / 2.0;
                let center = [cx, cy, 0.0];
                match inner {
                    Some(inner_radius) if inner_radius.is_finite() && inner_radius > 0.0 && inner_radius < radius => {
                        Ok(Stock::Tube { center, outer_radius: radius, inner_radius, z_min, z_max })
                    }
                    Some(_) => Err("a tube's inner radius must be above 0 and less than its outer radius".into()),
                    None if radius > 0.0 => Ok(Stock::Cylinder { center, radius, z_min, z_max }),
                    None => Err("the part's bounds make a cylinder with no radius".into()),
                }
            }
        }
    }
}

/// `size` rounded up to a whole number of `step` (unchanged without one). A size already a whole
/// number of steps, within a micron, stays as it is.
fn round_up(size: f64, step: Option<f64>) -> f64 {
    match step {
        Some(step) if step > 0.0 => (((size - 1e-3) / step).ceil() * step).max(step),
        _ => size,
    }
}

/// The largest machine coordinate an [`OffsetPlace`] may hold, mm (10 m: past every machine
/// table in the shop, small enough that a wrong unit or a stray digit is refused).
pub const OFFSET_PLACE_MAX: f64 = 10_000.0;

/// Where a setup's work offset sits on the machine (Iggy, 2026-12-10, for the machine
/// simulation's full travel check).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OffsetPlace {
    /// The register's values: the machine X, Y and Z of the WCS origin, mm, with every rotary at
    /// zero (where the shop probes it) and Z at the spindle gauge line (`Machine.spindle_gauge`,
    /// which tool lengths are measured from). Only the origin: the WCS axes on the machine are
    /// what the post already takes them to be.
    pub at: Vec3,
    /// Where the values came from.
    pub from: OffsetFrom,
}

/// Where an [`OffsetPlace`] came from.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum OffsetFrom {
    /// Typed by a person (read off the control, or a value the shop keeps for that vise). It wins
    /// over any fixture: nothing works it out again.
    Typed,
    /// Worked out from a fixture of this setup standing on the table: `use_id` is the fixture
    /// use ([`crate::FixtureUse::use_id`]) and `mount` the machine coordinates of that use's frame
    /// origin (same rotaries and gauge line as `at`). Whoever places the fixture works `at` out
    /// again when the fixture or zero moves; readers still read only `at`.
    Fixture { use_id: String, mount: Vec3 },
}

impl OffsetPlace {
    /// Why this place can't be used (a value not finite, or past [`OFFSET_PLACE_MAX`]; a
    /// fixture with no use id), else `None`.
    pub fn problem(&self) -> Option<String> {
        let usable = |v: &Vec3| v.iter().all(|c| c.is_finite() && c.abs() <= OFFSET_PLACE_MAX);
        if !usable(&self.at) {
            return Some(format!("the work offset's machine place must be finite and within {OFFSET_PLACE_MAX} mm"));
        }
        match &self.from {
            OffsetFrom::Typed => None,
            OffsetFrom::Fixture { use_id, mount } => {
                if use_id.trim().is_empty() {
                    Some("the work offset's fixture has no id".into())
                } else if !usable(mount) {
                    Some(format!("the fixture's machine place must be finite and within {OFFSET_PLACE_MAX} mm"))
                } else {
                    None
                }
            }
        }
    }

    /// The place after zero moved by `d` on the part (in the WCS axes, which are the machine's):
    /// the register moves by the same amount, a fixture's mount stays. Refused when the result
    /// can't be used.
    pub fn moved(&self, d: Vec3) -> Result<OffsetPlace, String> {
        let p = OffsetPlace { at: [self.at[0] + d[0], self.at[1] + d[1], self.at[2] + d[2]], from: self.from.clone() };
        match p.problem() {
            Some(why) => Err(why),
            None => Ok(p),
        }
    }
}

/// One more vise a setup runs in ([`Setup::run_on`]).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RunOn {
    /// The vise: a [`crate::FixtureUse::use_id`] of the setup's workholding. It holds its own copy
    /// of the stock, placed in it as the holding vise holds the setup's, and runs in its own
    /// [`crate::FixtureUse::offset`].
    pub use_id: String,
    /// Where that vise's work offset sits on the machine, as [`Setup::offset_place`] is for the
    /// holding vise's. `None`: not known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset_place: Option<OffsetPlace>,
}

/// The order a setup with several runs is cut in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunOrder {
    /// Each operation cuts every run before the next operation (one tool change per operation),
    /// the runs in snake order: the order reverses from one operation to the next, so a tool
    /// starts where the last one ended. The shop's habit in every multi-vise program it has
    /// (four read 2026-12-21).
    #[default]
    ByTool,
    /// The whole setup is cut in one run, then the next.
    ByPart,
}

impl RunOrder {
    #[must_use]
    pub fn is_by_tool(&self) -> bool {
        *self == RunOrder::ByTool
    }
}

/// What one slot of a setup's posted order does over its runs (for [`run_visits`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Visit {
    /// An operation that cuts with a tool: once in every run.
    Cuts,
    /// A typed (Manual NC) entry: once by tool, in every run by part (Verify Vera's ruling 4 on
    /// plan #608).
    Typed,
    /// An operation left out of the program: said once, at its place.
    LeftOut,
}

/// The order a setup's slots (its operations, in order) are cut over `runs` runs, as
/// `(slot, run)` pairs with run 0 the holding vise. The one order the post writes and the
/// simulation plays (plan #608; the INTERFACES run order rule).
///
/// - [`RunOrder::ByTool`]: each cutting slot in every run before the next slot, in snake order:
///   runs 0..n for the first cutting slot, then n..0, reversing after each cutting slot, as the
///   shop's own several-vise programs do (a probe op first probes every vise; the next tool
///   starts in the vise the last one ended in). A typed or left-out slot is visited once, as
///   run 0, and does not turn the snake.
/// - [`RunOrder::ByPart`]: every slot in run 0, then every cutting and typed slot in run 1, and
///   so on; a left-out slot only in run 0.
///
/// With one run (or none) each slot is visited once, as run 0.
#[must_use]
pub fn run_visits(slots: &[Visit], runs: usize, by: RunOrder) -> Vec<(usize, usize)> {
    let runs = runs.max(1);
    let mut out = Vec::new();
    match by {
        RunOrder::ByPart => {
            for run in 0..runs {
                for (j, slot) in slots.iter().enumerate() {
                    if run == 0 || *slot != Visit::LeftOut {
                        out.push((j, run));
                    }
                }
            }
        }
        RunOrder::ByTool => {
            let mut forward = true;
            for (j, slot) in slots.iter().enumerate() {
                if *slot == Visit::Cuts {
                    if forward {
                        out.extend((0..runs).map(|r| (j, r)));
                    } else {
                        out.extend((0..runs).rev().map(|r| (j, r)));
                    }
                    forward = !forward;
                } else {
                    out.push((j, 0));
                }
            }
        }
    }
    out
}

/// Why a post leaves a toolpath out of the program (see [`post_slot`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PostLeftOut {
    /// Nothing but section marks: Generate made nothing for it.
    NoMoves,
    /// Its tool is not in the job's tools.
    ToolMissing,
}

/// How a post takes one toolpath of a setup (one rule for the post, Simulate's check and its
/// playback, so they never drift; Verify Vera on #631): `Ok(Some(tool))` cuts with that tool,
/// `Ok(None)` is a Manual NC entry typed where it stands, `Err` is left out. A post may leave out
/// more than this (a work offset its control lacks, a Manual NC entry its control can't write,
/// cutter compensation it doesn't write), never less.
///
/// # Errors
/// Why the toolpath is left out.
pub fn post_slot<'t>(toolpath: &crate::Toolpath, tools: &'t [crate::Tool]) -> Result<Option<&'t crate::Tool>, PostLeftOut> {
    use crate::MoveKind;
    if toolpath.moves.iter().all(|m| matches!(m.kind, MoveKind::Section { .. })) {
        return Err(PostLeftOut::NoMoves);
    }
    if toolpath.moves.iter().any(|m| matches!(m.kind, MoveKind::Manual { .. })) {
        return Ok(None);
    }
    tools.iter().find(|t| t.id == toolpath.tool).map(Some).ok_or(PostLeftOut::ToolMissing)
}

/// One run of a setup: the vise it cuts in and the work offset it posts in.
#[derive(Clone, Debug, PartialEq)]
pub struct Run {
    /// The vise's use id; empty for the setup's own run when no vise holds its stock.
    pub use_id: String,
    pub offset: WorkOffset,
}

/// A work offset register. Decided 2026-12-05 (integrator): an enum, not an encoded number.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WorkOffset {
    /// G54 to G59: `number` is 54 to 59.
    Standard { number: u8 },
    /// Extended offsets, Haas G154 P1 to P99: `p` is 1 to 99.
    Extended { p: u8 },
}

impl WorkOffset {
    /// G54, the default.
    pub const G54: WorkOffset = WorkOffset::Standard { number: 54 };

    /// Whether the register exists on a control with G54-G59 and P1-P99 extended offsets.
    pub fn is_valid(self) -> bool {
        match self {
            WorkOffset::Standard { number } => (54..=59).contains(&number),
            WorkOffset::Extended { p } => (1..=99).contains(&p),
        }
    }

    /// The register as the shop says it: `G55`, `G154 P3`.
    pub fn name(self) -> String {
        match self {
            WorkOffset::Standard { number } => format!("G{number}"),
            WorkOffset::Extended { p } => format!("G154 P{p}"),
        }
    }
}

impl Default for WorkOffset {
    fn default() -> Self {
        WorkOffset::G54
    }
}

/// Where zero `to` is, in `from`'s axes (the two share their axes): every coordinate stored in
/// `from` drops by it to mean the same place in `to`.
fn zero_move(from: &Wcs, to: &Wcs) -> Result<Vec3, String> {
    let moved = [to.origin[0] - from.origin[0], to.origin[1] - from.origin[1], to.origin[2] - from.origin[2]];
    let y = [
        from.z_axis[1] * from.x_axis[2] - from.z_axis[2] * from.x_axis[1],
        from.z_axis[2] * from.x_axis[0] - from.z_axis[0] * from.x_axis[2],
        from.z_axis[0] * from.x_axis[1] - from.z_axis[1] * from.x_axis[0],
    ];
    let along = |a: Vec3| a[0] * moved[0] + a[1] * moved[1] + a[2] * moved[2];
    let d = [along(from.x_axis), along(y), along(from.z_axis)];
    if d.iter().all(|v| v.is_finite()) { Ok(d) } else { Err("the new zero is not a usable point".into()) }
}

/// Whether two work coordinate systems have the same axes (to 1e-9: an axis read back from a
/// picked face may differ in the last digits).
pub fn same_axes(a: &Wcs, b: &Wcs) -> bool {
    let same = |a: Vec3, b: Vec3| a.iter().zip(b).all(|(p, q)| (p - q).abs() <= 1e-9);
    same(a.x_axis, b.x_axis) && same(a.z_axis, b.z_axis)
}

/// Moves every height and point `op` stores by `d` (WCS), so it stays where it was on the part;
/// `otherwise` ends the refusal for what can't be carried (toolpath edits, multi-axis).
fn shift_operation(op: &mut crate::Operation, d: Vec3, otherwise: &str) -> Result<(), String> {
    if !op.edits.is_empty() {
        return Err(format!("{:?} has toolpath edits, which would not follow the new zero: remove them first, or {otherwise}", op.name));
    }
    match &mut op.kind {
        // Imported moves are stored, not made: they can't be moved without a new item and hash.
        crate::OperationKind::ThreeAxis(crate::Strategy::Locked(_)) => {
            return Err(format!("{:?} is an imported toolpath, which can't follow a new zero: {otherwise}", op.name));
        }
        crate::OperationKind::ThreeAxis(strategy) => shift_strategy(strategy, d),
        // A tilted plane's own heights are measured from its origin: only the origin moves.
        crate::OperationKind::Positional { origin, .. } => {
            *origin = [origin[0] - d[0], origin[1] - d[1], origin[2] - d[2]];
        }
        crate::OperationKind::MultiAxis(_) => {
            return Err(format!("{:?} is multi-axis, which can't follow a new zero yet: {otherwise}", op.name));
        }
    }
    Ok(())
}

/// `op`, stored in setup WCS `from`, as it must be stored in `to` to cut the same place on the
/// part (an operation moved to another setup, Bench Ben on #220). Refused, naming the operation,
/// when the setups are turned differently or the operation can't be carried; nothing changes then.
pub fn carry_operation(op: &mut crate::Operation, from: &Wcs, to: &Wcs) -> Result<(), String> {
    let otherwise = "make the toolpath in that setup";
    if !same_axes(from, to) {
        return Err(format!("{:?}: that setup is turned another way: {otherwise}", op.name));
    }
    let d = zero_move(from, to)?;
    if d.iter().all(|v| *v == 0.0) {
        return Ok(());
    }
    let mut moved = op.clone();
    shift_operation(&mut moved, d, otherwise)?;
    *op = moved;
    Ok(())
}

/// Moves what `strategy` stores in WCS coordinates by `-d` (see [`Setup::follow_moved_zero`]).
/// Every strategy is named, so a new one must say what it stores.
fn shift_strategy(strategy: &mut crate::Strategy, d: [f64; 3]) {
    use crate::Strategy as S;
    let passes = |p: &mut crate::Passes| {
        p.top -= d[2];
        p.bottom -= d[2];
        p.clearance_height -= d[2];
        p.retract_height -= d[2];
        // A height measured from the WCS itself is a WCS height and moves with the others; every
        // other reference is a level on the part or stock, which the engine measures again.
        if let Some(refs) = &mut p.height_refs {
            for r in [&mut refs.top, &mut refs.bottom, &mut refs.clearance, &mut refs.retract] {
                if r.from == crate::HeightFrom::Absolute {
                    r.offset -= d[2];
                }
            }
        }
    };
    match strategy {
        S::Face { passes: p, .. }
        | S::Contour2d { passes: p, .. }
        | S::Pocket2d { passes: p, .. }
        | S::Adaptive2d { passes: p, .. }
        | S::Slot { passes: p, .. }
        | S::Bore { passes: p, .. }
        | S::Trace { passes: p, .. }
        | S::Flow3d { passes: p, .. }
        | S::Blend3d { passes: p, .. } => passes(p),
        // A region boundary is drawn in the WCS's XY, so it moves with the zero.
        S::Adaptive3d { passes: p, boundary: b, .. }
        | S::Parallel3d { passes: p, boundary: b, .. }
        | S::Scallop3d { passes: p, boundary: b, .. }
        | S::Pencil3d { passes: p, boundary: b, .. }
        | S::Contour3d { passes: p, boundary: b, .. }
        | S::SteepShallow3d { passes: p, boundary: b, .. } => {
            passes(p);
            if let crate::Boundary3d::Region { loops } = b {
                for q in loops.iter_mut().flatten() {
                    *q = [q[0] - d[0], q[1] - d[1]];
                }
            }
        }
        // A drill's own heights come from its holes, but not a start somebody set.
        S::Drill { top, .. } => {
            if let Some(top) = top {
                top.z -= d[2];
                if let Some(r) = top.from.as_deref_mut().filter(|r| r.from == crate::HeightFrom::Absolute) {
                    r.offset -= d[2];
                }
            }
        }
        S::ThreadMill { top, bottom, .. } => {
            for z in [top, bottom].into_iter().flatten() {
                *z -= d[2];
            }
        }
        // The tenon's place is a WCS point; its clearance and retract are distances (as Scribe).
        S::DovetailFlanks { at, .. } => {
            for (a, d) in at.iter_mut().zip(d) {
                *a -= d;
            }
        }
        // Its retract is measured from `top`, so it follows by itself.
        S::Engrave(e) => {
            e.start = [e.start[0] - d[0], e.start[1] - d[1]];
            e.top -= d[2];
        }
        // Heights and places come from the picked geometry each time the toolpath is made.
        // A scribe's heights are distances above the top of the stock and part, not WCS heights.
        // A probe stores picked geometry and distances (overtravel, clearance), no WCS place.
        S::Chamfer2d { .. }
        | S::Scribe { .. }
        | S::Probe(_) => {}
        // A Manual NC entry has no place or height.
        S::ManualNc(_) => {}
        // Refused by `shift_operation` before it gets here (its moves are a stored item).
        S::Locked(_) => {}
    }
}
