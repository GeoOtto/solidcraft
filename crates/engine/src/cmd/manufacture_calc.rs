//! The shop calculators in Manufacture: a thread's limits, tap drill and three-wire figures
//! (cam-calc, on the kernel's thread service), and ISO 286 limits and fits (iso-fits). Read-only:
//! nothing here changes the design.

use serde_json::{Value, json};
use solidcraft_cam_calc as calc;
use solidcraft_iso_fits as fits;
use solidcraft_kernel_api::record::threads::{SizeLimits, ThreadSide, ThreadUnit};

use super::CommandSpec;
use crate::params::bad;
use crate::schema::manufacture::{Calculators, CalculatorsParams, FitLookup, FitLookupParams, ThreadCalc, ThreadCalcParams};
use crate::schema::{TypedContract, output_schema_for};
use crate::{EngineError, Result, Session};

const THREAD_CALC: TypedContract<ThreadCalcParams> = TypedContract::new();
const FIT_LOOKUP: TypedContract<FitLookupParams> = TypedContract::new();
const CALCULATORS: TypedContract<CalculatorsParams> = TypedContract::new();

/// The longest designation or fit text read.
const MAX_TEXT: usize = 80;

pub static COMMANDS: &[CommandSpec] = &[
    CommandSpec::new("cam.calculators", "Calculators", crate::checked!("cam.calculators", calculators))
        .icon("measure")
        .contract(&CALCULATORS)
        .output(output_schema_for::<Calculators>)
        .noundo()
        .doc_only()
        .params("Open the Calculators window in the app (thread and fit lookups; the same figures as `cam.thread_calc` and `cam.fit_lookup`). Headless calls are refused without changing the design"),
    CommandSpec::new("cam.thread_calc", "Thread Calculator", crate::checked!("cam.thread_calc", thread_calc))
        .contract(&THREAD_CALC)
        .output(output_schema_for::<ThreadCalc>)
        .noundo()
        .read_only()
        .doc_only()
        .params("designation: `1/4-20 UNC-2A`, `M8x1.25-6g`; class?; drill? mm; percent?; over_wires? mm → thread: {designation, unit, starts, left_hand, pitch, pitch_mm, tpi?, class?, limits?, limits_mm?, wires?: {best, range?, over_best?, note}, tap_drill?: {diameter_mm, percent?}, drill?: {diameter_mm, percent, mill_depth_mm}, for_percent?: {percent, diameter_mm}, from_wires?: {pitch_diameter_mm}}"),
    CommandSpec::new("cam.fit_lookup", "Fit Lookup", crate::checked!("cam.fit_lookup", fit_lookup))
        .contract(&FIT_LOOKUP)
        .output(output_schema_for::<FitLookup>)
        .noundo()
        .read_only()
        .doc_only()
        .params("size: mm; fit: `H7/g6`, or one class `H7` → fit: {size_mm, hole?, shaft?: {class, upper_um, lower_um, max_mm, min_mm}, kind?, max_clearance_um?, min_clearance_um?}"),
];

fn calculators(_s: &mut Session, _p: &Value) -> Result<Value> {
    Err(EngineError::Other("cam.calculators opens a window in the app; headless, use cam.thread_calc and cam.fit_lookup".into()))
}

fn text<'a>(cmd: &str, field: &str, v: &'a str) -> Result<&'a str> {
    let t = v.trim();
    if t.is_empty() || t.chars().count() > MAX_TEXT {
        return Err(bad(cmd, format!("`{field}` must be 1 to {MAX_TEXT} characters")));
    }
    Ok(t)
}

fn length(cmd: &str, field: &str, v: Option<f64>) -> Result<Option<f64>> {
    match v {
        Some(x) if !(x.is_finite() && x > 0.0 && x < 10_000.0) => Err(bad(cmd, format!("`{field}` must be a length above 0 mm"))),
        other => Ok(other),
    }
}

fn limits_json(l: &SizeLimits) -> Value {
    json!({
        "major_min": l.major_min, "major_max": l.major_max,
        "pitch_min": l.pitch_min, "pitch_max": l.pitch_max,
        "minor_min": l.minor_min, "minor_max": l.minor_max,
    })
}

fn thread_calc(_s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.thread_calc";
    let r: ThreadCalcParams = crate::schema::read(CMD, p)?;
    let designation = text(CMD, "designation", &r.designation)?;
    let class = r.class.as_deref().map(str::trim).filter(|c| !c.is_empty());
    if let Some(c) = class {
        text(CMD, "class", c)?;
    }
    let (drill, over) = (length(CMD, "drill", r.drill)?, length(CMD, "over_wires", r.over_wires)?);
    if let Some(pc) = r.percent
        && !(pc.is_finite() && pc > 0.0 && pc <= 100.0)
    {
        return Err(bad(CMD, "`percent` must be above 0 and at most 100"));
    }
    let k = solidcraft_kernel::backend::Solidcore;
    let t = calc::thread_report(&k, designation, class).map_err(|e| bad(CMD, e.to_string()))?;
    let inch = t.unit == ThreadUnit::Inch;
    // The standard's unit per mm, for what the shop types in mm.
    let per_mm = if inch { 1.0 / 25.4 } else { 1.0 };
    let mut out = json!({
        "designation": t.designation,
        "unit": if inch { "in" } else { "mm" },
        "starts": t.starts,
        "left_hand": t.left_hand,
        "pitch": t.pitch,
        "pitch_mm": t.pitch_mm,
    });
    if inch && t.pitch > 0.0 {
        out["tpi"] = json!(1.0 / t.pitch);
    }
    if let Some(c) = &t.class {
        out["class"] = json!({ "name": c.name, "side": if c.side == ThreadSide::External { "external" } else { "internal" } });
    }
    if let Some(l) = &t.limits {
        out["limits"] = limits_json(l);
    }
    if let Some(l) = &t.limits_mm {
        out["limits_mm"] = limits_json(l);
    }
    let half = t.included_angle.map(|a| a / 2.0);
    if let Some(w) = &t.wires {
        out["wires"] = json!({
            "best": w.best,
            "range": w.range.map(|(a, b)| [a, b]),
            "over_best": w.over_best.map(|(a, b)| [a, b]),
            "note": "no lead-angle correction: on coarse or multi-start threads a gauge-room reading can differ by a few tenths",
        });
        if let (Some(m), Some(half)) = (over, half) {
            let e = calc::pitch_diameter_from_wires(m * per_mm, t.pitch, w.best, half).map_err(|e| bad(CMD, e.to_string()))?;
            out["from_wires"] = json!({ "pitch_diameter": e, "pitch_diameter_mm": e / per_mm });
        }
    }
    // Every hole figure (percent of thread, the drill for a percent, the thread mill's depth)
    // works from the BASIC major, the thread's nominal size, whatever class was typed: an
    // external class's largest major is the basic one less its allowance (Vera, #93).
    use solidcraft_kernel_api::threads::Threads;
    let nominal = k.find(designation).ok().map(|f| f.dimensions.major).filter(|m| m.is_finite() && *m > 0.0);
    // The tap drill for the hole that takes this thread, also beside a bolt class (2A, 6g): the
    // same figure the shop's chart gives for 2B.
    let tap_drill = t.tap_drill.or_else(|| k.default_drill(designation).ok());
    if nominal.is_none() && (drill.is_some() || r.percent.is_some()) {
        return Err(bad(CMD, format!("{} has no nominal major diameter to work a percent of thread from", t.designation)));
    }
    if let Some(d) = &tap_drill {
        let mut tap = json!({ "diameter_mm": d.diameter_mm, "from_inch_table": d.unit == ThreadUnit::Inch });
        if let Some(maj) = nominal {
            tap["percent"] = json!(calc::percent_thread(maj, t.pitch, d.diameter_mm * per_mm).ok());
        }
        out["tap_drill"] = tap;
    }
    if let (Some(dr), Some(maj)) = (drill, nominal) {
        let d = dr * per_mm;
        let pc = calc::percent_thread(maj, t.pitch, d).map_err(|e| bad(CMD, e.to_string()))?;
        let depth = calc::thread_mill_depth(maj, d).map_err(|e| bad(CMD, e.to_string()))?;
        out["drill"] = json!({ "diameter_mm": dr, "percent": pc, "mill_depth": depth, "mill_depth_mm": depth / per_mm });
    }
    if let (Some(pc), Some(maj)) = (r.percent, nominal) {
        let d = calc::drill_for_percent(maj, t.pitch, pc).map_err(|e| bad(CMD, e.to_string()))?;
        out["for_percent"] = json!({ "percent": pc, "diameter": d, "diameter_mm": d / per_mm });
    }
    Ok(json!({ "thread": out }))
}

fn class_json(c: fits::Class, d: fits::Deviations, mm: f64) -> Value {
    let (max, min) = d.limits(mm);
    json!({ "class": c.to_string(), "upper_um": d.upper, "lower_um": d.lower, "max_mm": max, "min_mm": min })
}

fn fit_lookup(_s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.fit_lookup";
    let r: FitLookupParams = crate::schema::read(CMD, p)?;
    let fit = text(CMD, "fit", &r.fit)?.replace(' ', "");
    if !(r.size.is_finite() && r.size > 0.0) {
        return Err(bad(CMD, "`size` must be a length above 0 mm"));
    }
    let mm = r.size;
    let say = |e: fits::FitsError| bad(CMD, e.to_string());
    if fit.contains('/') {
        let (hole, shaft) = fits::parse_fit(&fit).map_err(say)?;
        let f = fits::fit(hole, shaft, mm).map_err(say)?;
        let kind = match f.kind {
            fits::FitKind::Clearance => "clearance",
            fits::FitKind::Transition => "transition",
            fits::FitKind::Interference => "interference",
        };
        return Ok(json!({ "fit": {
            "size_mm": mm,
            "hole": class_json(hole, f.hole, mm),
            "shaft": class_json(shaft, f.shaft, mm),
            "kind": kind,
            "max_clearance_um": f.max_clearance,
            "min_clearance_um": f.min_clearance,
        }}));
    }
    let class = fits::Class::parse(&fit).map_err(say)?;
    let d = fits::deviations(class, mm).map_err(say)?;
    let side = if class.feature == fits::Feature::Hole { "hole" } else { "shaft" };
    Ok(json!({ "fit": { "size_mm": mm, side: class_json(class, d, mm) } }))
}

#[cfg(test)]
#[path = "manufacture_calc_tests.rs"]
mod tests;
