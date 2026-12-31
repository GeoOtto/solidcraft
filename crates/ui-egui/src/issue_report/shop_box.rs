//! Report a bug in the shop's build (`shop-build`, this fork only): the report goes to the shop's
//! own bug-report box, not to SolidCraft's GitHub or ticket server (George, 2026-12-07: "have the
//! report a bug thing go straight to me", his pick on the card: the shop's bug-report box).
//!
//! The box is the shop's update server on this PC (port 5179, `POST /report`, the same route the
//! flag in ProShop's header uses). It files the report under this PC's name in the shop's shared
//! Bug review folder, where the shop's reviewer picks it up within minutes. No account is needed
//! and nothing leaves the shop. The request carries the shop's local header (`X-ProShop-Local`),
//! as every caller of a shop helper does; a program sends no `Origin`, which the helper accepts.
//!
//! What is sent: the report's title, the person's answers and the technical details (the same
//! text the GitHub draft would carry), and, when the draft keeps its screenshot, that picture
//! inside the report's page copy. Sending runs on its own thread; the form shows the outcome.

use std::sync::{Arc, Mutex};

use super::{Draft, limited};

/// The shop's update server on this PC.
const BOX: &str = "127.0.0.1:5179";
/// The box keeps at most 4,000 characters of text; the full report rides in the page copy.
const MAX_TEXT: usize = 3_900;
/// The box keeps at most 2 MB of page copy; the screenshot is scaled to fit well inside it.
const MAX_SHOT_WIDTH: u32 = 1_600;

type Outcome = Arc<Mutex<Option<Result<String, String>>>>;

fn outcome_id() -> egui::Id {
    egui::Id::unique("issue_report.shop_box")
}

/// Send `draft` to the shop's box in the background. [`poll`] gives the outcome.
pub(super) fn send(draft: &mut Draft, ctx: &egui::Context) {
    let title = draft.report_title();
    let body = draft.report_body();
    let shot = draft.image.clone();
    let outcome: Outcome = Arc::new(Mutex::new(None));
    ctx.data_mut(|d| d.insert_temp(outcome_id(), outcome.clone()));
    draft.note = "Sending your report to the shop…".into();
    let ctx = ctx.clone();
    let spawned = std::thread::Builder::new().name("shop bug report".into()).spawn(move || {
        let result = payload(&title, &body, shot.as_deref()).and_then(|json| post(&json));
        if let Ok(mut slot) = outcome.lock() {
            *slot = Some(result);
        }
        ctx.request_repaint();
    });
    if let Err(e) = spawned {
        draft.note = format!("The report could not be sent: {e}. Use Copy report and send the text to George.");
    }
}

/// The outcome of the last [`send`], once, as the note the form shows.
pub(super) fn poll(draft: &mut Draft, ctx: &egui::Context) {
    let Some(outcome) = ctx.data(|d| d.get_temp::<Outcome>(outcome_id())) else { return };
    let Some(result) = outcome.lock().ok().and_then(|mut slot| slot.take()) else { return };
    ctx.data_mut(|d| d.remove::<Outcome>(outcome_id()));
    draft.note = match result {
        Ok(id) => format!("Sent to the shop's bug-report box (report {id}). Thank you. You can close this window."),
        Err(why) => format!("The report could not be sent: {why}. Use Copy report and send the text to George."),
    };
}

/// The JSON the box takes (`bug_reports.record` in the shop's update server).
fn payload(title: &str, body: &str, shot: Option<&egui::ColorImage>) -> Result<String, String> {
    use crate::help::VERSION;
    let commit = crate::help::commit();
    let name = crate::fork_options::APP_TITLE;
    let mut page = format!(
        "<!doctype html><meta charset=\"utf-8\"><title>{name} bug report</title><h1>{}</h1><p>{name}, based on SolidCraft {VERSION} ({commit})</p><pre>{}</pre>",
        escape(title),
        escape(body)
    );
    if let Some(shot) = shot {
        page.push_str(&format!(
            "<p>Screenshot kept in the report:</p><img style=\"max-width:100%\" src=\"data:image/jpeg;base64,{}\">",
            jpeg_base64(shot)?
        ));
    }
    let json = serde_json::json!({
        "kind": "bug",
        "title": limited(&format!("{name}: {title}"), 200),
        "text": limited(&format!("[{name}] {title}\nSolidCraft {VERSION} ({commit})\n\n{body}"), MAX_TEXT),
        "scriptVersion": limited(name, 40),
        "browser": format!("{name}, SolidCraft {VERSION} ({commit}), {} {}", std::env::consts::OS, std::env::consts::ARCH),
        "page": page,
        "screen": false,
    });
    serde_json::to_string(&json).map_err(|e| e.to_string())
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// The screenshot as a JPEG, at most [`MAX_SHOT_WIDTH`] wide, in base64.
fn jpeg_base64(shot: &egui::ColorImage) -> Result<String, String> {
    let [w, h] = shot.size;
    let (w, h) = (u32::try_from(w).map_err(|e| e.to_string())?, u32::try_from(h).map_err(|e| e.to_string())?);
    let rgb: Vec<u8> = shot.pixels.iter().flat_map(|p| [p.r(), p.g(), p.b()]).collect();
    let picture = image::RgbImage::from_raw(w, h, rgb).ok_or("the screenshot has the wrong size")?;
    let picture = if w > MAX_SHOT_WIDTH {
        let height = (u64::from(h) * u64::from(MAX_SHOT_WIDTH) / u64::from(w).max(1)).max(1);
        image::imageops::resize(&picture, MAX_SHOT_WIDTH, u32::try_from(height).map_err(|e| e.to_string())?, image::imageops::FilterType::Triangle)
    } else {
        picture
    };
    let mut bytes = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 80).encode_image(&picture).map_err(|e| e.to_string())?;
    Ok(base64(&bytes))
}

fn base64(bytes: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk.iter().enumerate().fold(0u32, |n, (i, b)| n | u32::from(*b) << (16 - 8 * i));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(ABC[((n >> (18 - 6 * i)) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// One `POST /report` to the box; the report's id, or why it failed in plain words.
#[cfg(not(target_arch = "wasm32"))]
fn post(json: &str) -> Result<String, String> {
    use std::io::{Read, Write};
    use std::time::Duration;
    let unreachable = "the shop's tools page isn't running on this PC (its bug-report box answers at 127.0.0.1:5179)";
    let address = BOX.parse::<std::net::SocketAddr>().map_err(|e| e.to_string())?;
    let mut stream = std::net::TcpStream::connect_timeout(&address, Duration::from_secs(3)).map_err(|_| unreachable.to_string())?;
    stream.set_read_timeout(Some(Duration::from_secs(30))).map_err(|e| e.to_string())?;
    stream.set_write_timeout(Some(Duration::from_secs(30))).map_err(|e| e.to_string())?;
    let head = format!(
        "POST /report HTTP/1.1\r\nHost: {BOX}\r\nX-ProShop-Local: 1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        json.len()
    );
    stream.write_all(head.as_bytes()).and_then(|()| stream.write_all(json.as_bytes())).map_err(|_| unreachable.to_string())?;
    let mut answer = Vec::new();
    // The box closes the connection once it has answered.
    let _ = stream.take(1 << 20).read_to_end(&mut answer);
    answered(&String::from_utf8_lossy(&answer))
}

#[cfg(target_arch = "wasm32")]
fn post(_json: &str) -> Result<String, String> {
    Err("the browser version cannot reach the shop's bug-report box".into())
}

/// The report's id from the box's answer, or its own message.
fn answered(answer: &str) -> Result<String, String> {
    let body = answer.split_once("\r\n\r\n").map_or("", |(_, body)| body);
    let reply: serde_json::Value = serde_json::from_str(body.trim()).map_err(|_| "the shop's tools page gave no answer".to_string())?;
    if reply["ok"] == serde_json::Value::Bool(true) {
        Ok(reply["id"].as_str().unwrap_or("filed").to_string())
    } else {
        Err(reply["message"].as_str().unwrap_or("the shop's tools page refused it").to_string())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn base64_matches_the_standard_alphabet() {
        assert_eq!(super::base64(b""), "");
        assert_eq!(super::base64(b"f"), "Zg==");
        assert_eq!(super::base64(b"fo"), "Zm8=");
        assert_eq!(super::base64(b"foo"), "Zm9v");
        assert_eq!(super::base64(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn the_box_answer_gives_the_id_or_its_message() {
        let ok = "HTTP/1.0 200 OK\r\nContent-Type: application/json\r\n\r\n{\"ok\": true, \"id\": \"20261207T142000Z-ab12\"}";
        assert_eq!(super::answered(ok), Ok("20261207T142000Z-ab12".into()));
        let refused = "HTTP/1.0 403 Forbidden\r\n\r\n{\"ok\": false, \"message\": \"Not allowed\"}";
        assert_eq!(super::answered(refused), Err("Not allowed".into()));
        assert!(super::answered("").is_err());
    }

    /// Against a real box on this machine: `cargo test --features shop-build -- --ignored
    /// posts_to_a_running_box` with the shop's update server (or a copy of its `/report`) on 5179.
    #[test]
    #[ignore = "needs the shop's update server on 127.0.0.1:5179"]
    fn posts_to_a_running_box() {
        let shot = egui::ColorImage::new([2000, 1000], vec![egui::Color32::from_rgb(64, 103, 176); 2000 * 1000]);
        let json = super::payload("Test from shop_box", "## Actual behavior\nA test report", Some(&shot)).expect("payload");
        let id = super::post(&json).expect("the box files it");
        assert!(!id.is_empty());
    }

    #[test]
    fn the_report_carries_the_text_and_escapes_the_page() {
        let json = super::payload("Pocket <fails>", "## Actual behavior\nIt broke & stopped", None).expect("payload");
        let v: serde_json::Value = serde_json::from_str(&json).expect("json");
        assert_eq!(v["kind"], "bug");
        assert_eq!(v["screen"], false);
        // Our own number leads, and SolidCraft's is still told.
        assert_eq!(v["title"], format!("{}: Pocket <fails>", crate::fork_options::APP_TITLE));
        assert!(v["text"].as_str().is_some_and(|t| t.contains(crate::help::VERSION)));
        assert!(v["text"].as_str().is_some_and(|t| t.contains("It broke & stopped")));
        assert!(v["page"].as_str().is_some_and(|p| p.contains("Pocket &lt;fails&gt;") && !p.contains("<fails>")));
    }
}
