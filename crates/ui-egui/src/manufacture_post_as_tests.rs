use serde_json::json;

use super::*;
use crate::scenario::Harness;

fn posted(app: &mut SolveApp, program: &str) -> serde_json::Value {
    let mut params = json!({ "program": program });
    add_to(app, program, None, &mut params);
    params["post_as"].clone()
}

#[test]
fn a_try_stays_picked_for_its_program_and_proven_is_posted_once() {
    let mut h = Harness::new();
    let app = &mut h.app;
    assert_eq!(posted(app, "a"), json!("program"));
    pick(&mut app.manufacture_actions.post_as, "a", 1);
    assert_eq!(posted(app, "b"), json!("program"), "a try is never posted for another program");
    assert_eq!(posted(app, "a"), json!("try_rough"));
    assert_eq!(posted(app, "a"), json!("try_rough"), "the next try");
    pick(&mut app.manufacture_actions.post_as, "a", 6);
    // Stopped, refused or with no program written, Proven stays picked for the next press.
    let written = json!({"held": false, "program": "a.nc"});
    for answer in [Err("no".to_string()), Ok(json!({"held": true})), Ok(json!({"held": false, "program": null}))] {
        assert_eq!(posted(app, "a"), json!("proven"));
        answered(&mut app.manufacture_actions.post_as, "a", &answer);
    }
    assert_eq!(posted(app, "a"), json!("proven"));
    answered(&mut app.manufacture_actions.post_as, "a", &Ok(written.clone()));
    assert_eq!(posted(app, "a"), json!("program"));
    // Picked while the post ran: the new choice is kept.
    pick(&mut app.manufacture_actions.post_as, "a", 6);
    posted(app, "a");
    pick(&mut app.manufacture_actions.post_as, "a", 1);
    answered(&mut app.manufacture_actions.post_as, "a", &Ok(written.clone()));
    assert_eq!(posted(app, "a"), json!("try_rough"));
    // Asked for in the menu it is for that one post, and what was picked stays.
    let mut params = json!({ "program": "a" });
    add_to(app, "a", Some("proven"), &mut params);
    assert_eq!(params["post_as"], json!("proven"));
    answered(&mut app.manufacture_actions.post_as, "a", &Ok(written));
    assert_eq!(posted(app, "a"), json!("try_rough"));
    // Every choice is one the command reads.
    for choice in CHOICES {
        let refused = app.run("cam.post", json!({ "setup": "none", "post_as": choice })).unwrap_err();
        assert!(!refused.contains("post_as"), "{refused}");
    }
}

#[test]
fn a_short_part_name_typed_is_saved_by_the_post_and_a_wrong_one_stays_with_its_reason() {
    let mut h = Harness::new();
    let app = &mut h.app;
    app.manufacture_actions.post_as.typed = Some("11D6 ".into());
    posted(app, "a");
    assert_eq!(app.session.doc.manufacture.short_part.as_deref(), Some("11D6"));
    assert!(app.manufacture_actions.post_as.typed.is_none());
    app.manufacture_actions.post_as.typed = Some("0 bad".into());
    posted(app, "a");
    assert_eq!(app.session.doc.manufacture.short_part.as_deref(), Some("11D6"));
    assert!(app.manufacture_actions.post_as.refused.is_some());
}
