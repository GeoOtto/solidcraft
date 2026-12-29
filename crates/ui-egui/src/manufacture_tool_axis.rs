//! The tool axis in an operation form: a box filled by clicking a flat face, the machine's two
//! rotary angles typed instead of a face, and which way X runs on the tilted plane.

use solidcraft_engine::doc::Document;

use crate::manufacture_operation_form::{OperationForm, PickInto, PlaneChange, tip, trim_number};
use crate::manufacture_page as page;
use crate::ui_kit;

/// What the rows ask for.
pub(crate) enum Asked {
    /// The next click in the view goes here.
    Pick(PickInto),
    /// Back to the setup's orientation.
    Clear,
    Plane(PlaneChange),
}

/// Whether an angle was typed that the tool axis doesn't follow yet.
pub(crate) fn typed(form: &OperationForm) -> bool {
    form.plane_angles != form.plane_angles_set
}

/// A box filled by a click in the view, with an x that empties it.
fn pick_box(ui: &mut egui::Ui, label: &str, text: &str, active: bool, filled: bool, clear: &str) -> (bool, bool) {
    ui_kit::row(ui, label, |ui| {
        let field = ui_kit::selection_field(ui, text, ui_kit::Selection { active, filled });
        field.widget_info(|| {
            let mut info = egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), label);
            info.current_text_value = Some(text.to_owned());
            info
        });
        crate::scenario::publish_target(&format!("cam:pick-box:{label}"), field.rect);
        let mut cleared = false;
        if filled {
            let side = egui::Vec2::splat(solidcraft_theme::Tokens::get().space_24);
            let at = egui::Rect::from_center_size(egui::pos2(field.rect.right() - side.x / 2.0, field.rect.center().y), side);
            let x = ui_kit::icon_button_at(ui, at, "close", clear);
            crate::scenario::publish_target(&format!("cam:pick-box-clear:{label}"), at);
            cleared = x.clicked();
        }
        (field.clicked() && !cleared, cleared)
    })
}

/// The Tool axis rows; what was asked in them.
pub(crate) fn rows(doc: &Document, ui: &mut egui::Ui, form: &mut OperationForm) -> Option<Asked> {
    let mut asked = None;
    let tilted = form.orientation == 1 && form.work_plane.is_some();
    let picking = form.pick_into == PickInto::PlaneFace;
    let degrees = |(_, _, z): &([f64; 3], [f64; 3], [f64; 3])| {
        trim_number((cad_geom::det::DetMath::det_acos(z[2].clamp(-1.0, 1.0)).to_degrees() * 100.0).round() / 100.0)
    };
    let text = match (&form.work_plane, picking) {
        (Some(plane), _) if tilted => tr!("ui.cam_op_plane_face_at", angle = &degrees(plane)).to_string(),
        (_, true) => tr!("ui.cam_op_axis_pick").to_string(),
        _ => tr!("ui.cam_op_axis_setup").to_string(),
    };
    let (clicked, cleared) =
        tip(ui, tr!("ui.cam_op_tip_axis"), |ui| pick_box(ui, tr!("ui.cam_op_orientation"), &text, picking, tilted, tr!("ui.cam_op_axis_clear")));
    if cleared {
        asked = Some(Asked::Clear);
    } else if clicked {
        asked = Some(Asked::Pick(if picking { PickInto::Geometry } else { PickInto::PlaneFace }));
    }
    let addresses = solidcraft_engine::cmd::manufacture_plane::rotary_addresses(&doc.manufacture, &form.setup);
    if let Some(addresses) = addresses.filter(|_| tilted || picking || typed(form)) {
        let names = addresses.map(String::from);
        let [first, second] = &names;
        let help = tr!("ui.cam_op_tip_axis_angles", first = first, second = second).to_string();
        let typing = tip(ui, &help, |ui| {
            page::typed_in(ui, |ui| {
                ui_kit::boxes_row(ui, tr!("ui.cam_op_axis_angles"), &[first, second], |ui, i| {
                    if let (Some(name), Some(box_)) = (names.get(i), form.plane_angles.get_mut(i)) {
                        // No angle of this machine stands the tool there.
                        ui_kit::hint_row(ui, name, box_, tr!("ui.cam_op_axis_no_angle"));
                    }
                });
            })
        });
        // Both boxes first: the tool axis turns once they are left, not between the two.
        if typed(form) && !typing && asked.is_none() {
            asked = Some(Asked::Plane(PlaneChange::Angles));
        }
    }
    if tilted {
        let picking = form.pick_into == PickInto::PlaneEdge;
        let edge = form.plane_x_edge.is_some();
        let text = match (picking, edge) {
            (true, false) => tr!("ui.cam_op_axis_x_pick"),
            (_, true) => tr!("ui.cam_op_plane_x_edge"),
            (false, false) => tr!("ui.cam_op_plane_x_wcs"),
        };
        let (clicked, cleared) =
            tip(ui, tr!("ui.cam_op_tip_plane_x"), |ui| pick_box(ui, tr!("ui.cam_op_plane_x"), text, picking, edge, tr!("ui.cam_op_tip_plane_wcs_x")));
        if cleared {
            asked = Some(Asked::Plane(PlaneChange::WcsX));
        } else if clicked {
            asked = Some(Asked::Pick(if picking { PickInto::Geometry } else { PickInto::PlaneEdge }));
        }
        let flip = ui_kit::action_row;
        if tip(ui, tr!("ui.cam_op_tip_plane_flip"), |ui| flip(ui, "cam_op_plane_flip", tr!("ui.cam_op_plane_flip"))) {
            asked = Some(Asked::Plane(PlaneChange::Flip));
        }
        if let Some(info) = &form.plane_info {
            let tone = if form.plane_out_of_reach { ui_kit::StatusTone::Error } else { ui_kit::StatusTone::Dim };
            ui_kit::status_line(ui, info, tone);
        }
    }
    if let Some(note) = &form.plane_note {
        ui_kit::status_line(ui, note, ui_kit::StatusTone::Warning);
    }
    asked
}
