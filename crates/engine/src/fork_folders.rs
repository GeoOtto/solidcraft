//! The per-user folder names of this fork's builds (GeoOtto/solidcraft, the shop's CAM copy).
//!
//! George's Preview build (the `preview` feature) tries features before they are reviewed, so it
//! keeps its settings, recovery, imports, logs, control and cache files in folders of its own:
//! anything it writes in a newer shape never reaches his working build. Every other build keeps
//! SolidCraft's own folders. Kept in one file so merging upstream changes stays easy; each folder
//! function names these constants instead of the bare name.

/// The app's folder under the per-user data, settings and cache folders on Windows and macOS.
pub const TITLE_CASE: &str = if cfg!(feature = "preview") { "SolidCraft Preview" } else { "SolidCraft" };

/// The same folder on other systems, in lower case.
pub const LOWER_CASE: &str = if cfg!(feature = "preview") { "solidcraft-preview" } else { "solidcraft" };

#[cfg(test)]
mod tests {
    #[test]
    fn only_the_preview_build_moves_its_folders() {
        let expected = if cfg!(feature = "preview") { ("SolidCraft Preview", "solidcraft-preview") } else { ("SolidCraft", "solidcraft") };
        assert_eq!((super::TITLE_CASE, super::LOWER_CASE), expected);
    }
}
