use serde_json::json;

use super::*;

fn library_text(ids: &[&str]) -> String {
    let tool = |id: &str| {
        json!({
            "id": id, "number": 1, "length_offset": 1, "diameter_offset": 1, "kind": "flat_end_mill", "description": id, "diameter": 12.7,
            "corner_radius": 0.0, "flute_length": 25.4, "shoulder_length": 25.4, "body_length": 38.1, "overall_length": 0.0,
            "shaft_diameter": 12.7, "flutes": 3, "coolant": "flood"
        })
    };
    let tools: Vec<Value> = ids.iter().map(|id| tool(id)).collect();
    json!({"format": "solidcraft-tool-library/1", "name": "x", "source": null, "tools": tools}).to_string()
}

/// What the files hold: each library with its tools' ids.
fn shown(files: &ToolFiles) -> Vec<(String, Vec<String>)> {
    let ids = |tools: &Value| tools.as_array().unwrap().iter().map(|t| t["id"].as_str().unwrap().to_string()).collect();
    files.libraries().0.iter().map(|l| (l.name.clone(), ids(&l.tools))).collect()
}

/// The libraries show from the copy on the PC, also with the drive gone, and a look at the folder
/// reads only the files that changed.
#[test]
fn the_last_copy_shows_at_once_and_only_changed_files_are_read_again() {
    let dir = tempfile::tempdir().unwrap();
    let (shop, kept) = (dir.path().join("shop"), dir.path().join("pc").join("kept.json"));
    std::fs::create_dir_all(&shop).unwrap();
    let write = |name: &str, text: &str| std::fs::write(shop.join(name), text).unwrap();
    write("500.json", &library_text(&["a"]));
    write("750.json", &library_text(&["b"]));
    write("manifest.json", r#"{"format": "solidcraft-tool-library/1", "libraries": []}"#);
    write("old feeds.json", r#"{"format": "solidcraft-shop-feeds", "rows": []}"#);
    write("cut short.json", r#"{"format": "solidcraft-tool-library/1", "tools": ["#);
    let folder = shop.to_string_lossy().to_string();
    let one = |name: &str, ids: &[&str]| (name.to_string(), ids.iter().map(|id| id.to_string()).collect::<Vec<_>>());

    let mut files = ToolFiles::kept(&folder, Some(&kept));
    assert!(files.is_empty());
    assert_eq!(files.look(), Ok(true));
    assert_eq!(shown(&files), [one("500", &["a"]), one("750", &["b"])]);
    assert_eq!(files.libraries().1, ["cut short"]);
    assert_eq!(files.names(), ["500", "750", "cut short"]);
    files.keep(&kept);

    // The next start: the copy, and nothing to read again. Text put in by hand shows it wasn't.
    let mut files = ToolFiles::kept(&folder, Some(&kept));
    assert_eq!(shown(&files), [one("500", &["a"]), one("750", &["b"])]);
    files.files.get_mut("500").unwrap().text = library_text(&["kept"]);
    assert_eq!(files.look(), Ok(false));
    assert_eq!(shown(&files), [one("500", &["kept"]), one("750", &["b"])]);

    // Refresh reads that one too, though its date and size are as they were.
    let mut all = files.clone();
    all.read_all_again();
    assert_eq!(all.look(), Ok(true));
    assert_eq!(shown(&all), [one("500", &["a"]), one("750", &["b"])]);
    assert_eq!(all.look(), Ok(false), "once only");

    // One file changed, one gone and one new.
    write("750.json", &library_text(&["b", "c"]));
    write("VF9.json", &library_text(&["d"]));
    std::fs::remove_file(shop.join("cut short.json")).unwrap();
    assert_eq!(files.look(), Ok(true));
    assert_eq!(shown(&files), [one("500", &["kept"]), one("750", &["b", "c"]), one("VF9", &["d"])]);
    assert_eq!(files.look(), Ok(false));

    // A file that can't be read, or is cut off partway, keeps showing what was last read of it,
    // and is named once, also after the next start, until it reads again.
    let whole = library_text(&["d", "e"]);
    for broken in [&[0xff, 0xfe][..], &whole.as_bytes()[..whole.len() / 2]] {
        std::fs::write(shop.join("VF9.json"), broken).unwrap();
        for _ in 0..2 {
            assert_eq!(files.look(), Ok(true));
            assert_eq!(shown(&files).last(), Some(&one("VF9", &["d"])));
            assert_eq!(files.libraries().1, ["VF9"]);
            let next = dir.path().join("next.json");
            files.keep(&next);
            files = ToolFiles::kept(&folder, Some(&next));
        }
    }
    write("VF9.json", &library_text(&["d", "e"]));
    assert_eq!(files.look(), Ok(true));
    assert_eq!(shown(&files).last(), Some(&one("VF9", &["d", "e"])));
    assert!(files.libraries().1.is_empty());

    // Another folder's copy is never this one's, and a drive that is gone leaves the last copy.
    assert!(ToolFiles::kept("elsewhere", Some(&kept)).is_empty());
    std::fs::remove_dir_all(&shop).unwrap();
    let mut files = ToolFiles::kept(&folder, Some(&kept));
    assert!(files.look().is_err());
    assert_eq!(shown(&files).len(), 2);
    // A damaged copy is no copy.
    std::fs::write(&kept, "{").unwrap();
    assert!(ToolFiles::kept(&folder, Some(&kept)).is_empty());
}
