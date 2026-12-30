//! The link between a setup held by a dovetail tenon and the pre-op (OP 40) that cuts it
//! (`Setup::made_by`). Decided 2026-12-09 (Verify Vera, plan "Dovetail pre-op OP 40"): the held
//! setup keeps its own box and tenon, which every reader reads; when the pre-op is gone, or its
//! blank or tenon differs, both setups say so. Nothing here fails or changes anything.
//!
//! The Conservative stock of the held setup's operations is a superset of any tenon the pre-op
//! leaves stock on: it keeps the whole box as material, the tenon's flank wedges included
//! (`cam_sim`'s stock from a box with a tenon).

use crate::{OperationKind, Setup, SetupFinding, Stock, StockAxis, Strategy, Tenon, Vec3};
use cad_geom::det::DetMath;

/// How far a blank's or a tenon's length may differ between the two setups, mm.
pub const PRE_OP_LENGTH_TOL: f64 = 0.01;
/// How far a tenon's angle or direction may differ between the two setups, radians (0.1°).
pub const PRE_OP_ANGLE_TOL: f64 = 0.1 * std::f64::consts::PI / 180.0;

/// The findings `setup` gets from its links: from its own `made_by` (the pre-op is gone, or
/// differs), and from every other setup of `setups` that names it as its pre-op (they differ).
/// Empty when nothing is linked.
pub fn pre_op_findings(setups: &[Setup], setup: &Setup) -> Vec<SetupFinding> {
    let mut out = Vec::new();
    if let Some(id) = &setup.made_by {
        match setups.iter().find(|s| s.id == *id && s.id != setup.id) {
            None => out.push(SetupFinding::PreOpMissing { pre_op: id.clone() }),
            Some(pre) => {
                if let Some(what) = differences(setup, pre) {
                    out.push(SetupFinding::PreOpDiffers { other: pre.name.clone(), what });
                }
            }
        }
    }
    for held in setups.iter().filter(|s| s.id != setup.id && s.made_by.as_deref() == Some(setup.id.as_str())) {
        if let Some(what) = differences(held, setup) {
            out.push(SetupFinding::PreOpDiffers { other: held.name.clone(), what });
        }
    }
    out
}

impl Setup {
    /// A copy with [`pre_op_findings`], [`Setup::offset_findings`], [`Setup::run_findings`] and a
    /// dovetail that was changed in Design added to its findings, for what reports a setup (the
    /// sheet, Post and Simulate warnings).
    pub fn with_pre_op_findings(&self, setups: &[Setup]) -> Setup {
        let mut out = self.clone();
        let found = pre_op_findings(setups, self).into_iter().chain(self.offset_findings()).chain(self.run_findings());
        for f in found.chain(self.changed_tenon()) {
            if !out.findings.contains(&f) {
                out.findings.push(f);
            }
        }
        out
    }
}

impl Setup {
    /// The setup's offset against the one of the fixture holding its stock: one
    /// [`SetupFinding::OffsetDiffersFromFixture`] when they differ, else none.
    #[must_use]
    pub fn offset_findings(&self) -> Vec<SetupFinding> {
        match crate::holding_use(&self.workholding) {
            Some(u) => match u.offset {
                Some(o) if o != self.wcs.offset => vec![SetupFinding::OffsetDiffersFromFixture {
                    fixture: u.use_id().to_string(),
                    fixture_offset: o,
                    setup_offset: self.wcs.offset,
                }],
                _ => Vec::new(),
            },
            None => Vec::new(),
        }
    }

    /// The dovetail this setup's stock was typed with, where a change in Design took it off.
    fn changed_tenon(&self) -> Option<SetupFinding> {
        let typed = self.stock_typed.as_ref()?.stock.tenon();
        (typed.is_some() && self.stock.tenon().is_none()).then_some(SetupFinding::ChangedTenon)
    }

    /// Sets `wcs.offset` to the offset of the fixture holding the stock, when it has one and it
    /// differs. Gives the offset it replaced, so the command that called it can say so in its
    /// reply: a work offset never changes without a word (Verify Vera). Commands call it when a
    /// setup's workholding is made, or another fixture (or offset) holds the stock.
    pub fn follow_holding_offset(&mut self) -> Option<crate::WorkOffset> {
        match crate::holding_use(&self.workholding).and_then(|u| u.offset) {
            Some(o) if o != self.wcs.offset => Some(std::mem::replace(&mut self.wcs.offset, o)),
            _ => None,
        }
    }
}

/// What differs between the held setup and its pre-op, in words, or `None` when they agree.
fn differences(held: &Setup, pre: &Setup) -> Option<String> {
    let mut what: Vec<&str> = Vec::new();
    // As they were typed: what a person changed of one in Design is said on its own.
    let Stock::Box { min: hmin, max: hmax, tenon } = held.typed_stock() else {
        return Some("the held setup's stock is not a box with a tenon".into());
    };
    let Some(want) = tenon else {
        return Some("the held setup's stock has no tenon".into());
    };
    let Stock::Box { min: pmin, max: pmax, .. } = pre.typed_stock() else {
        return Some("the pre-op's stock is not a box".into());
    };
    // The blank: each of the held setup's box edges against the pre-op's along the same design
    // direction.
    let held_axes = axes(held);
    let pre_axes = axes(pre);
    let held_size = sub(*hmax, *hmin);
    let pre_size = sub(*pmax, *pmin);
    let mut blank_ok = true;
    for (i, a) in held_axes.iter().enumerate() {
        match pre_axes.iter().position(|b| parallel(*a, *b)) {
            Some(j) if (held_size[i] - pre_size[j]).abs() <= PRE_OP_LENGTH_TOL => {}
            _ => blank_ok = false,
        }
    }
    if !blank_ok {
        what.push("blank size");
    }
    if held.stock_typed.is_some() || pre.stock_typed.is_some() {
        what.push("the stock was changed in Design");
    }
    // The tenon: the pre-op's dovetail flanks operation's own copy.
    let Some(cut) = pre_op_tenon(pre) else {
        what.push("no dovetail flanks toolpath in the pre-op");
        return Some(what.join(", "));
    };
    if (want.width - cut.width).abs() > PRE_OP_LENGTH_TOL {
        what.push("tenon width");
    }
    if (want.height - cut.height).abs() > PRE_OP_LENGTH_TOL {
        what.push("tenon height");
    }
    if !((want.angle - cut.angle).abs() <= PRE_OP_ANGLE_TOL) {
        what.push("tenon angle");
    }
    if !parallel(along(&held_axes, want.along), along(&pre_axes, cut.along)) {
        what.push("tenon direction");
    }
    (!what.is_empty()).then(|| what.join(", "))
}

/// The tenon the pre-op cuts: its first dovetail flanks operation that is not suppressed.
fn pre_op_tenon(pre: &Setup) -> Option<&Tenon> {
    pre.operations.iter().filter(|o| !o.suppressed).find_map(|o| match &o.kind {
        OperationKind::ThreeAxis(Strategy::DovetailFlanks { tenon, .. })
        | OperationKind::Positional { strategy: Strategy::DovetailFlanks { tenon, .. }, .. } => Some(tenon),
        _ => None,
    })
}

/// The setup's X, Y and Z axes in design coordinates (Y = Z x X).
fn axes(s: &Setup) -> [Vec3; 3] {
    let (x, z) = (s.wcs.x_axis, s.wcs.z_axis);
    let y = [z[1] * x[2] - z[2] * x[1], z[2] * x[0] - z[0] * x[2], z[0] * x[1] - z[1] * x[0]];
    [x, y, z]
}

fn along(axes: &[Vec3; 3], a: StockAxis) -> Vec3 {
    match a {
        StockAxis::X => axes[0],
        StockAxis::Y => axes[1],
    }
}

fn sub(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

/// The two directions are the same line (either sense), within [`PRE_OP_ANGLE_TOL`]. A zero or
/// non-finite direction is parallel to nothing.
fn parallel(a: Vec3, b: Vec3) -> bool {
    let la = (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt();
    let lb = (b[0] * b[0] + b[1] * b[1] + b[2] * b[2]).sqrt();
    if !(la > 0.0 && lb > 0.0 && la.is_finite() && lb.is_finite()) {
        return false;
    }
    let c = ((a[0] * b[0] + a[1] * b[1] + a[2] * b[2]) / (la * lb)).abs();
    c >= PRE_OP_ANGLE_TOL.det_cos()
}
