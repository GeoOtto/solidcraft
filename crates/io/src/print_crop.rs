//! A scan row's crop of the print picture it was read off (cam-plan "Plan - Reading scanned
//! prints"): which picture, which pixels, and the crop as PNG, so the person accepting a number
//! read from a scan compares it with the print itself, not with the reading of it. Shared by
//! `solidcraft-cli print-callouts` and the app's `print.read`.

use crate::print_read::PagePicture;

/// Room round a scan row's box in its crop, millimetres on the sheet.
pub const CROP_MARGIN_MM: f64 = 3.0;

/// Slack when asking whether a picture holds a row's box, millimetres on the sheet.
pub const HOLDS_SLACK_MM: f64 = 0.5;

/// Which of a page's pictures a scan row was read off, and the pixels to crop from it: the one
/// its spans name (`named`: each span's picture and middle on the sheet), else the smallest
/// picture whose place on the sheet holds the row's box (a detail pasted over a scan is the one
/// on top); and the box grown by [`CROP_MARGIN_MM`] in that picture's pixels `[x0, y0, x1, y1]`.
/// `area` is the row's box as page fractions from the top-left.
pub fn crop_rect(pictures: &[PagePicture], area: [f64; 4], named: &[(u32, [f64; 2])]) -> Result<(usize, [f64; 4]), String> {
    let first = pictures.first().ok_or("the page has no picture")?;
    let (w, h) = (first.width_mm, first.height_mm);
    // The row's box in sheet mm from the lower-left.
    let (bx0, by0, bx1, by1) = (area[0] * w, (1.0 - area[3]) * h, area[2] * w, (1.0 - area[1]) * h);
    let mut best: Option<(usize, f64)> = None;
    for (k, pic) in pictures.iter().enumerate() {
        let m = pic.to_sheet_mm;
        let (pw, ph) = (f64::from(pic.width_px), f64::from(pic.height_px));
        let pts = [[0.0, 0.0], [pw, 0.0], [pw, ph], [0.0, ph]].map(|[x, y]| [m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]]);
        let lo = |i: usize| pts.iter().map(|p| p[i]).fold(f64::INFINITY, f64::min);
        let hi = |i: usize| pts.iter().map(|p| p[i]).fold(f64::NEG_INFINITY, f64::max);
        let holds = lo(0) <= bx0 + HOLDS_SLACK_MM && hi(0) >= bx1 - HOLDS_SLACK_MM && lo(1) <= by0 + HOLDS_SLACK_MM && hi(1) >= by1 - HOLDS_SLACK_MM;
        let size = (hi(0) - lo(0)) * (hi(1) - lo(1));
        if holds && size.is_finite() && best.is_none_or(|(_, s)| size < s) {
            best = Some((k, size));
        }
    }
    // The pictures the row's own spans name, when they agree on one.
    let inside =
        |p: [f64; 2]| p[0] >= bx0 - HOLDS_SLACK_MM && p[0] <= bx1 + HOLDS_SLACK_MM && p[1] >= by0 - HOLDS_SLACK_MM && p[1] <= by1 + HOLDS_SLACK_MM;
    let mut names = named.iter().filter(|(_, at)| inside(*at)).map(|(n, _)| *n);
    let own = names.next().filter(|n| names.all(|m| m == *n)).and_then(|n| pictures.iter().position(|p| p.picture == n));
    let k = match (own, best) {
        (Some(k), _) => k,
        (None, Some((k, _))) => k,
        (None, None) => return Err("no picture on its page holds its box".to_owned()),
    };
    let m = pictures[k].to_sheet_mm;
    let det = m[0] * m[3] - m[1] * m[2];
    if !(det.abs() > 1e-12) {
        return Err(format!("picture {} is drawn flat", pictures[k].picture));
    }
    let to_px = |x: f64, y: f64| {
        let (x, y) = (x - m[4], y - m[5]);
        [(m[3] * x - m[2] * y) / det, (m[0] * y - m[1] * x) / det]
    };
    let (gx0, gy0, gx1, gy1) = (bx0 - CROP_MARGIN_MM, by0 - CROP_MARGIN_MM, bx1 + CROP_MARGIN_MM, by1 + CROP_MARGIN_MM);
    let px = [to_px(gx0, gy0), to_px(gx1, gy0), to_px(gx1, gy1), to_px(gx0, gy1)];
    let lo = |i: usize| px.iter().map(|p| p[i]).fold(f64::INFINITY, f64::min);
    let hi = |i: usize| px.iter().map(|p| p[i]).fold(f64::NEG_INFINITY, f64::max);
    Ok((k, [lo(0), lo(1), hi(0), hi(1)]))
}

/// The pixels `rect` (as [`crop_rect`] gives them) of `picture`, written as PNG; the box is
/// clamped to the picture, and a box wholly outside it is an error.
pub fn crop_png(picture: &PagePicture, rect: [f64; 4]) -> Result<Vec<u8>, String> {
    let img = image::load_from_memory(&picture.bytes).map_err(|e| format!("page {} picture {}: {e}", picture.page, picture.picture))?;
    let clamp = |v: f64, hi: u32| v.clamp(0.0, f64::from(hi)) as u32;
    let (x0, x1) = (clamp(rect[0].floor(), img.width()), clamp(rect[2].ceil(), img.width()));
    let (y0, y1) = (clamp(rect[1].floor(), img.height()), clamp(rect[3].ceil(), img.height()));
    if x1 <= x0 || y1 <= y0 {
        return Err(format!("its box falls outside picture {}", picture.picture));
    }
    let crop = img.crop_imm(x0, y0, x1 - x0, y1 - y0);
    let mut png = std::io::Cursor::new(Vec::new());
    crop.write_to(&mut png, image::ImageFormat::Png).map_err(|e| e.to_string())?;
    Ok(png.into_inner())
}

#[cfg(test)]
mod tests {
    use super::crop_rect;
    use crate::print_read::PagePicture;

    /// A picture `w` x `h` pixels at `scale` mm a pixel, its top-left corner at sheet mm `at`
    /// (y up), on a 200 x 100 mm sheet.
    fn picture(picture: u32, w: u32, h: u32, scale: f64, at: [f64; 2]) -> PagePicture {
        PagePicture {
            page: 1,
            picture,
            format: "png",
            bytes: Vec::new(),
            width_px: w,
            height_px: h,
            to_sheet_mm: [scale, 0.0, 0.0, -scale, at[0], at[1]],
            width_mm: 200.0,
            height_mm: 100.0,
            short_rows: 0,
        }
    }

    /// A row read off a detail pasted over the scan is cropped from the detail; a row elsewhere
    /// from the scan; a box no picture holds gets a reason, not a crop.
    #[test]
    fn a_scan_row_is_cropped_from_the_picture_it_was_read_off() {
        let pictures = [picture(1, 400, 200, 0.5, [0.0, 100.0]), picture(2, 100, 50, 0.4, [120.0, 80.0])];
        // Detail: x 120..160 mm, y 60..80 mm up = 0.2..0.4 down as a page fraction.
        let (k, rect) = crop_rect(&pictures, [0.65, 0.25, 0.75, 0.35], &[]).unwrap();
        assert_eq!(k, 1);
        // 130..150 mm grown by 3 mm, in the detail's 0.4 mm pixels from x 120 mm.
        assert!((rect[0] - 17.5).abs() < 1e-9 && (rect[2] - 82.5).abs() < 1e-9, "{rect:?}");
        assert!((rect[1] - 5.0).abs() < 1e-9 && (rect[3] - 45.0).abs() < 1e-9, "{rect:?}");
        let (k, rect) = crop_rect(&pictures, [0.1, 0.6, 0.2, 0.7], &[]).unwrap();
        assert_eq!(k, 0);
        assert!((rect[0] - 34.0).abs() < 1e-9 && (rect[1] - 114.0).abs() < 1e-9, "{rect:?}");
        let small = [picture(1, 100, 50, 0.4, [120.0, 80.0])];
        assert!(crop_rect(&small, [0.1, 0.6, 0.2, 0.7], &[]).unwrap_err().contains("no picture"));
        assert!(crop_rect(&[], [0.1, 0.6, 0.2, 0.7], &[]).is_err());
        let mut flat = picture(1, 400, 200, 0.5, [0.0, 100.0]);
        flat.to_sheet_mm = [0.5, 0.0, 0.5, 0.0, 0.0, 0.0];
        assert!(crop_rect(&[flat], [0.1, 0.6, 0.2, 0.7], &[]).is_err());
        // A span read off the big scan where the detail also sits: the picture it names wins.
        let (k, _) = crop_rect(&pictures, [0.65, 0.25, 0.75, 0.35], &[(1, [140.0, 70.0])]).unwrap();
        assert_eq!(k, 0);
        // Spans that disagree, or name a picture the page lacks, fall back to the smallest.
        assert_eq!(crop_rect(&pictures, [0.65, 0.25, 0.75, 0.35], &[(1, [140.0, 70.0]), (2, [135.0, 70.0])]).unwrap().0, 1);
        assert_eq!(crop_rect(&pictures, [0.65, 0.25, 0.75, 0.35], &[(9, [140.0, 70.0])]).unwrap().0, 1);
    }
}
