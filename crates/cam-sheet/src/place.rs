//! The part a design is for, when it was opened by hand: read from where it lies in the shop's
//! customers folder, `<customers>\<customer>\<part>\...`, else from its file's name. And the page
//! in the shop's system that goes on to that part's Work Order.

use crate::JobContext;

const SEPARATORS: [char; 2] = ['\\', '/'];

/// A part's folder in the customers folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PartPlace {
    /// The customer's folder name and the part's, as the path writes them.
    pub customer: String,
    pub part: String,
    /// The part's folder, in the path's own words, and the separator the path uses after it.
    pub folder: String,
    pub sep: char,
}

/// The part folder that `path` is inside. Folders are compared one by one, whatever their
/// capitals, split at `\` or `/` whatever system reads them.
pub fn part_place(path: &str, customers: &str) -> Option<PartPlace> {
    let customers = customers.trim().trim_end_matches(SEPARATORS);
    let wanted = customers.split(SEPARATORS).count();
    let mut names = path.split(SEPARATORS);
    // The customers folder must be the start of the path: a copy of it elsewhere is not it.
    if customers.is_empty() || !customers.split(SEPARATORS).all(|w| names.next().is_some_and(|n| n.eq_ignore_ascii_case(w))) {
        return None;
    }
    // Something must follow the part's name, or it is a file lying in the customer's folder.
    let (customer, part, _) = (names.next()?, names.next()?, names.next()?);
    let plain = |n: &str| !n.trim().is_empty() && n != "." && n != "..";
    if !plain(customer) || !plain(part) {
        return None;
    }
    // The part's folder: the path up to the separator after the part's name.
    let (at, sep) = path.match_indices(SEPARATORS).nth(wanted + 1)?;
    let folder = path.get(..at)?.to_string();
    Some(PartPlace { customer: customer.to_string(), part: part.to_string(), folder, sep: sep.chars().next()? })
}

/// The part folder of the job's programs, else of the open design.
pub fn job_place(job: &JobContext, design: Option<&str>, customers: &str) -> Option<PartPlace> {
    let at = |path| part_place(path, customers);
    job.sheet_folder.as_deref().and_then(at).or_else(|| design.and_then(at))
}

/// The open design's part: the job's part number, else its part folder's name, else its file's name
/// up to the revision, model or op it goes on with (`TP-1000_3D_Model_Rev_B.step`). The last is a
/// guess, so show what is made of it before it is used.
pub fn part_name(job: &JobContext, design: Option<&str>, customers: &str) -> Option<String> {
    let given = job.part_number.as_deref().map(str::trim).filter(|p| !p.is_empty()).map(str::to_string);
    given.or_else(|| job_place(job, design, customers).map(|p| p.part.trim().to_string())).or_else(|| part_in_file_name(design?))
}

fn part_in_file_name(path: &str) -> Option<String> {
    let file = path.rsplit(SEPARATORS).next()?;
    let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
    let lower = stem.to_ascii_lowercase();
    let end = ["_rev", "_3d", "_op", " rev "].iter().filter_map(|w| lower.find(w)).min().unwrap_or(stem.len());
    let part = stem.get(..end)?.trim();
    (!part.is_empty()).then(|| part.to_string())
}

/// The page of the shop's system at `site` (`https://proshop.example.com`) that looks up the part
/// folder and goes on to its Active Work Order. The names are only ever percent-encoded words after
/// the `#`, so a folder's name can't change where the link goes. `None` for a site that is not an
/// https address of one host.
pub fn work_order_page(site: &str, place: &PartPlace) -> Option<String> {
    let site = site.trim().trim_end_matches('/');
    let host = site.get(..8).filter(|s| s.eq_ignore_ascii_case("https://")).and_then(|_| site.get(8..))?;
    let plain = !host.is_empty() && host.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':'));
    plain.then(|| format!("https://{host}/procnc/parts/#mmtOpenWorkOrder={}/{}", encoded(&place.customer), encoded(&place.part)))
}

fn encoded(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for b in text.trim().bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
#[path = "place_tests.rs"]
mod tests;
