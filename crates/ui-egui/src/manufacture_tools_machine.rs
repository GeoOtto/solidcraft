//! The machines' loaded tools in the job's Tools list (George, 2026-12-21; plan
//! `cam-plan/Plan - Machine tool lists that stay true (2026-12-21).md`).
//!
//! For each setup machine with a tool library, a section "Loaded in the VF-2SS": who last set the
//! list, the machine's tools by pocket, and what this job would change there (Load, Swap, Edited,
//! or not written and why). Showing it never adds a tool to the job; "Use in this job" does, linked
//! to the machine's copy. The first time a job shows a machine it remembers what it saw
//! (`cam.tools.machine_seen`), so Post never overwrites a pocket another job changed since.
//!
//! The machine's library is read from the shared folder when the design changes or Refresh is
//! pressed, never every frame.

use crate::ui_kit;
use serde_json::{Value, json};

/// One machine's section, as last read.
#[derive(Clone, Debug)]
pub struct Section {
    pub setup: String,
    pub machine: String,
    /// `cam.tools.machine_loadout`'s answer, or why it couldn't be read.
    pub read: Result<Value, String>,
}

/// The sections and what they were read for.
#[derive(Default)]
pub struct Sections {
    /// What they were read for ([`read_key`]) and when: a design edit that leaves the job's tools,
    /// setups and machines alone never reads the shared folder again (Verify Vera on #595).
    key: Option<u64>,
    read_at: Option<web_time::Instant>,
    pub list: Vec<Section>,
    /// The machine tool picked in a section: (setup, tool id).
    pub pick: Option<(String, String)>,
}

/// One setup per machine library: the first setup naming each machine that has a tool library.
fn machine_setups(program: &Value) -> Vec<(String, String)> {
    let machines = program["machines"].as_array().cloned().unwrap_or_default();
    let mut seen: Vec<String> = Vec::new();
    let mut out = Vec::new();
    for s in program["setups"].as_array().into_iter().flatten() {
        let Some(id) = s["machine"].as_str() else { continue };
        let Some(m) = machines.iter().find(|m| m["id"] == id) else { continue };
        let Some(library) = m["tool_library"].as_str() else { continue };
        if seen.iter().any(|l| l == library) {
            continue;
        }
        seen.push(library.to_string());
        out.push((s["id"].as_str().unwrap_or_default().to_string(), m["name"].as_str().unwrap_or_default().to_string()));
    }
    out
}

/// How often an open Tools list reads the machines' lists again with nothing changed here: another
/// PC's Post shows up within this.
pub const READ_AGAIN: std::time::Duration = std::time::Duration::from_secs(30);

/// What the sections depend on: the job's tools, setups (each one's machine), machines and the
/// library folder. Any other edit leaves it alone.
pub fn read_key(program: &Value, folder: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    program["tools"].to_string().hash(&mut h);
    program["machines"].to_string().hash(&mut h);
    for s in program["setups"].as_array().into_iter().flatten() {
        (s["id"].to_string(), s["machine"].to_string()).hash(&mut h);
    }
    program["machine_lists"].to_string().hash(&mut h);
    folder.hash(&mut h);
    h.finish()
}

/// Whether the sections must be read again: asked, never read, what they depend on changed, or
/// [`READ_AGAIN`] passed.
pub fn due(sections: &Sections, key: u64, now: web_time::Instant, force: bool) -> bool {
    force || sections.key != Some(key) || sections.read_at.is_none_or(|at| now.duration_since(at) >= READ_AGAIN)
}

/// Reads each machine's section again when [`due`], and remembers a machine the job hasn't seen
/// yet.
pub fn refresh(app: &mut crate::SolveApp, program: &Value, sections: &mut Sections, force: bool) {
    let folder = app.preferences.cam_tool_library.trim().to_string();
    let now = web_time::Instant::now();
    if !due(sections, read_key(program, &folder), now, force) {
        return;
    }
    let mut list = Vec::new();
    let mut remember = Vec::new();
    for (setup, machine) in machine_setups(program) {
        let read = if folder.is_empty() {
            Err(tr!("ui.cam_tools_machine_no_folder", machine = &machine).to_string())
        } else {
            app.session.execute("cam.tools.machine_loadout", &json!({"folder": folder, "setup": setup})).map_err(|e| e.to_string())
        };
        if read.as_ref().is_ok_and(|r| r["seen"] == json!(false)) {
            remember.push(setup.clone());
        }
        list.push(Section { setup, machine, read });
    }
    let remembered = !remember.is_empty();
    for setup in remember {
        let _ = app.run("cam.tools.machine_seen", json!({"folder": folder, "setup": setup}));
    }
    sections.list = list;
    // Remembering changes what the job saw: key on the program after it, so the next frame
    // doesn't read again.
    let after = if remembered {
        app.session.execute("cam.program", &json!({})).map(|v| v["program"].clone()).unwrap_or(Value::Null)
    } else {
        program.clone()
    };
    sections.key = Some(read_key(&after, &folder));
    sections.read_at = Some(now);
}

/// "Last set by 2-10865 OP50, 2026-12-21 14:04" in this computer's time, or that no job has set it.
pub fn stamp_line(set_by: &Value) -> String {
    stamp_line_in(set_by, crate::revision_dialog::offset_at)
}

/// [`stamp_line`] with the zone's offset (seconds east of UTC at a time) given; UTC, said so, when
/// the zone can't be read.
pub fn stamp_line_in(set_by: &Value, offset: impl Fn(i64) -> Option<i64>) -> String {
    match (set_by["job"].as_str(), set_by["at"].as_str()) {
        (Some(job), Some(at)) => tr!("ui.cam_tools_machine_set_by", job = job, when = &local_when(at, offset)).to_string(),
        _ => tr!("ui.cam_tools_machine_never_set").to_string(),
    }
}

/// An RFC 3339 UTC time ("2026-12-21T19:04:31Z") as "2026-12-21 14:04" in the zone, else as written
/// with "UTC".
fn local_when(at: &str, offset: impl Fn(i64) -> Option<i64>) -> String {
    let utc = || {
        let when = at.trim_end_matches('Z').replacen('T', " ", 1);
        format!("{} UTC", when.get(..16).unwrap_or(&when))
    };
    let num = |r: std::ops::Range<usize>| at.get(r).and_then(|t| t.parse::<i64>().ok());
    let (Some(y), Some(m), Some(d), Some(hh), Some(mm)) = (num(0..4), num(5..7), num(8..10), num(11..13), num(14..16)) else {
        return utc();
    };
    // Days since 1970-01-01 of a civil date (Howard Hinnant's days_from_civil).
    let yy = if m <= 2 { y - 1 } else { y };
    let era = yy.div_euclid(400);
    let yoe = yy - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let secs = (era * 146_097 + doe - 719_468) * 86_400 + hh * 3600 + mm * 60;
    let Some(off) = offset(secs) else { return utc() };
    let local = secs + off;
    let (y, m, d) = crate::revision_dialog::civil_from_days(local.div_euclid(86_400));
    let rem = local.rem_euclid(86_400);
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02}", rem / 3600, rem % 3600 / 60)
}

/// What this job would change on the machine, one line per job tool that isn't the same.
pub fn change_lines(read: &Value, job_tools: &[Value]) -> Vec<String> {
    let name = |tools: &[Value], id: &str| {
        tools.iter().find(|t| t["id"] == id).and_then(|t| t["description"].as_str()).filter(|d| !d.trim().is_empty()).unwrap_or(id).to_string()
    };
    let machine = read["tools"].as_array().cloned().unwrap_or_default();
    let mut out = Vec::new();
    for m in read["marks"].as_array().into_iter().flatten() {
        let id = m["tool"].as_str().unwrap_or_default();
        let number = m["number"].to_string();
        let tool = name(job_tools, id);
        let line = match m["mark"].as_str() {
            Some("load") => tr!("ui.cam_tools_mark_load", number = &number, tool = &tool).to_string(),
            Some("swap") => {
                let old = name(&machine, m["replaces"].as_str().unwrap_or_default());
                tr!("ui.cam_tools_mark_swap", number = &number, old = &old, tool = &tool).to_string()
            }
            Some("edited") => {
                // The engine's own words for each change (lengths in inches), else the field names.
                let words =
                    |key: &str| m[key].as_array().into_iter().flatten().filter_map(|f| f.as_str()).map(|f| f.replace('_', " ")).collect::<Vec<_>>();
                let changes = words("changes");
                let fields = if changes.is_empty() { words("fields").join(", ") } else { changes.join("; ") };
                tr!("ui.cam_tools_mark_edited", number = &number, fields = &fields).to_string()
            }
            Some("left_out") => {
                tr!("ui.cam_tools_mark_left_out", number = &number, tool = &tool, why = m["why"].as_str().unwrap_or_default()).to_string()
            }
            _ => continue,
        };
        out.push(line);
    }
    out
}

/// A machine tool as the job takes it: linked to the machine's copy, in its pocket when free.
pub fn taken(program: &Value, library: &str, machine_tool: &Value) -> Value {
    let mut t = machine_tool.clone();
    let number = machine_tool["number"].as_u64().and_then(|n| u32::try_from(n).ok()).unwrap_or(1);
    let id = machine_tool["id"].as_str().unwrap_or_default().to_string();
    let free = crate::manufacture_tools::free_number(program, number);
    let taken_ids: Vec<&str> = program["tools"].as_array().into_iter().flatten().filter_map(|x| x["id"].as_str()).collect();
    let mut job_id = id.clone();
    let mut n = 2;
    while taken_ids.contains(&job_id.as_str()) {
        job_id = format!("{id}-{n}");
        n += 1;
    }
    if let Some(o) = t.as_object_mut() {
        o.insert("id".into(), json!(job_id));
        o.insert("number".into(), json!(free));
        o.insert("length_offset".into(), json!(free));
        o.insert("diameter_offset".into(), json!(free));
        let mut synced = machine_tool.clone();
        if let Some(s) = synced.as_object_mut() {
            s.remove("source");
        }
        o.insert("source".into(), json!({"library": library, "tool": id, "synced": synced}));
    }
    t
}

/// The sections, under the job's list. Returns a command to run, if one was asked for.
pub fn show(ui: &mut egui::Ui, sections: &mut Sections, program: &Value, refresh_asked: &mut bool) -> Option<(&'static str, Value)> {
    let job_tools = program["tools"].as_array().cloned().unwrap_or_default();
    let mut run = None;
    for s in &sections.list {
        ui_kit::text(ui, &tr!("ui.cam_tools_machine_section", machine = &s.machine), ui_kit::Text::Heading("cam_tools_machine_section"));
        let read = match &s.read {
            Ok(r) => r,
            Err(why) => {
                ui_kit::text(
                    ui,
                    &tr!("ui.cam_tools_machine_unread", machine = &s.machine, why = why),
                    ui_kit::Text::Note("cam_tools_machine_unread"),
                );
                continue;
            }
        };
        ui_kit::text(ui, &stamp_line(&read["set_by"]), ui_kit::Text::Note("cam_tools_machine_stamp"));
        let library = read["library"].as_str().unwrap_or_default();
        let mut tools = read["tools"].as_array().cloned().unwrap_or_default();
        tools.sort_by_key(|t| t["number"].as_u64().unwrap_or(0));
        egui::ScrollArea::vertical().id_salt(("cam_tools_machine", &s.setup)).max_height(ui_kit::row_height() * 8.0).show(ui, |ui| {
            for t in &tools {
                let id = t["id"].as_str().unwrap_or_default();
                let picked = sections.pick.as_ref().is_some_and(|(setup, tool)| *setup == s.setup && tool == id);
                let text = format!("T{}  {}", t["number"], t["description"].as_str().unwrap_or_default());
                let style = if picked { ui_kit::Text::SelectedNameCell } else { ui_kit::Text::NameCell(false) };
                let r = ui_kit::text(ui, &text, style);
                if ui.interact(r.rect, ui.scope_id().with(("cam_machine_tool", &s.setup, id)), egui::Sense::click()).clicked() {
                    sections.pick = Some((s.setup.clone(), id.to_string()));
                }
            }
        });
        for line in change_lines(read, &job_tools) {
            ui_kit::text(ui, &line, ui_kit::Text::Note("cam_tools_machine_change"));
        }
        let picked = sections.pick.as_ref().filter(|(setup, _)| *setup == s.setup).and_then(|(_, id)| tools.iter().find(|t| t["id"] == id.as_str()));
        ui.horizontal_wrapped(|ui| {
            if ui_kit::icon_label_button(ui, tr!("ui.cam_tools_machine_use"), "new", picked.is_some(), false)
                .on_hover_text(tr!("ui.cam_tools_machine_use_help"))
                .clicked()
                && let Some(t) = picked
            {
                run = Some(("cam.tools.add", json!({"tools": [taken(program, library, t)]})));
            }
            if ui_kit::icon_label_button(ui, tr!("ui.cam_tools_machine_refresh"), "refresh", true, false).clicked() {
                *refresh_asked = true;
            }
        });
    }
    run
}

#[cfg(test)]
#[path = "manufacture_tools_machine_tests.rs"]
mod tests;
