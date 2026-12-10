//! Stored preferences on the Manufacture page (`PAGE_MANUFACTURE`): the shop's starting values for
//! new CAM operations and setups. A new operation copies them into itself when it is made, so
//! Generate, Post and Simulate never read them and a saved job means the same on every PC (plan
//! "Lean forms and shop defaults", 2026-12-10). Lengths are mm, angles degrees, feeds mm/min.
//!
//! Each entry is one field of `Prefs`, in `preference_settings!`'s form:
//! `field: Type = default, PAGE[, accept(range)][ => control(...)];`. Add a new preference
//! to the file of the page whose Defaults resets it, in alphabetical order by field name, so
//! two new preferences rarely land on the same line.

macro_rules! manufacture_preferences {
    ($next:ident $(, $rest:ident)* ; $($fields:tt)*) => {
        $next! { $($rest),* ; $($fields)*
            /// A new bore's turns at full size.
            cam_bore_finish_turns: u32 = 1, PAGE_MANUFACTURE, accept(1..=20);
            /// A new chamfer's tip offset: how far past the edge the tool's point runs, mm (0.5 mm).
            cam_chamfer_tip_offset: f64 = 0.5, PAGE_MANUFACTURE, accept(0.0..=25.4);
            /// A new operation's clearance height above the top, mm (0.4 in, George 2026-12-07).
            cam_clearance_above: f64 = 0.4 * 25.4, PAGE_MANUFACTURE, accept(0.0..=254.0);
            /// A new drilling cycle's dwell at the bottom, seconds.
            cam_drill_dwell: f64 = 0.0, PAGE_MANUFACTURE, accept(0.0..=60.0);
            /// A new engraving's R plane above the face, mm (0.1 in, George's G47 add-in).
            cam_engrave_clearance: f64 = 2.54, PAGE_MANUFACTURE, accept(0.0..=254.0);
            /// A new engraving's depth, mm (0.005 in).
            cam_engrave_depth: f64 = 0.127, PAGE_MANUFACTURE, accept(0.001..=25.4);
            /// A new engraving's cutting feed, mm/min (15 in/min).
            cam_engrave_feed: f64 = 381.0, PAGE_MANUFACTURE, accept(1.0..=100000.0);
            /// A new engraving's letter height, mm (0.125 in).
            cam_engrave_height: f64 = 3.175, PAGE_MANUFACTURE, accept(0.01..=254.0);
            /// A new engraving's plunge feed, mm/min (10 in/min).
            cam_engrave_plunge: f64 = 254.0, PAGE_MANUFACTURE, accept(1.0..=100000.0);
            /// A new contour's finishing stepover, mm (0.010 in).
            cam_finish_stepover: f64 = 0.254, PAGE_MANUFACTURE, accept(0.001..=254.0);
            /// A new 2D adaptive's way with a cut that would bite past its load: 0 slows the feed,
            /// 1 keeps the bite even.
            cam_heavy_bite: usize = 0, PAGE_MANUFACTURE, accept(0..=1);
            /// A new operation's lead-in and lead-out radius, mm.
            cam_lead_radius: f64 = 1.0, PAGE_MANUFACTURE, accept(0.0..=254.0);
            /// A new probing operation's clearance around the feature, mm.
            cam_probe_clearance: f64 = solidcraft_engine::doc::manufacture::model::probe::DEFAULT_PROBE_CLEARANCE, PAGE_MANUFACTURE, accept(0.0..=254.0);
            /// The ramp angle a new operation gets when its Ramp box is ticked, degrees (ramping
            /// stays off by default, George 2026-12-08).
            cam_ramp_angle: f64 = 3.0, PAGE_MANUFACTURE, accept(0.1..=90.0);
            /// A new operation's retract height above the top, mm (0.2 in, George 2026-12-07).
            cam_retract_above: f64 = 0.2 * 25.4, PAGE_MANUFACTURE, accept(0.0..=254.0);
            /// A new tapping cycle taps rigid.
            cam_rigid_tap: bool = true, PAGE_MANUFACTURE;
            /// A new bore or thread mill ends with a spring pass.
            cam_spring_pass: bool = false, PAGE_MANUFACTURE;
            /// A new steep and shallow's steep angle from flat, degrees (George 2026-12-06).
            cam_steep_angle: f64 = 30.0, PAGE_MANUFACTURE, accept(1.0..=89.0);
        }
    };
}
