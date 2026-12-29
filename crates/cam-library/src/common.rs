//! The work materials every shop has, so a setup's Material list is never empty: the shop's own file
//! ([`crate::materials`]) goes first and these fill in what it doesn't name. They hold names only.
//! What to run each at comes from the shop's speeds and feeds by the name's group
//! ([`crate::shop_feeds::material_group`]); no number of anyone's is in here.
//!
//! An id is saved in designs, so one is never renamed or used again for another material.

use std::sync::OnceLock;

use crate::materials::{Material, Materials, normalise};
use crate::shop_feeds::material_group;

/// Id, name, and the other ways a job or a print writes it.
const COMMON: &[(&str, &str, &[&str])] = &[
    ("al-2024", "2024 Aluminum", &["2024", "2024-T3", "2024-T351", "Aluminum 2024"]),
    ("al-5052", "5052 Aluminum", &["5052", "5052-H32", "Aluminum 5052"]),
    ("al-6061", "6061 Aluminum", &["6061", "6061-T6", "6061-T651", "6061-T6511", "Aluminum 6061", "Aluminum 6061-T6", "Aluminum 6061-T651"]),
    ("al-6063", "6063 Aluminum", &["6063", "6063-T5", "6063-T52", "Aluminum 6063"]),
    ("al-6101", "6101 Aluminum", &["6101", "6101-T6", "6101-T61", "Aluminum 6101"]),
    ("al-7075", "7075 Aluminum", &["7075", "7075-T6", "7075-T651", "7075-T73", "Aluminum 7075", "Aluminum 7075-T6"]),
    ("al-cast-plate", "Cast aluminum tooling plate", &["MIC-6", "MIC 6", "MIC6", "ATP-5", "Tooling plate", "Cast tooling plate"]),
    ("st-1018", "1018 Steel", &["1018", "1018 CRS", "Steel 1018", "CRS", "Cold rolled steel"]),
    ("st-1020", "1020 Steel", &["1020", "Steel 1020", "HRS", "Hot rolled steel"]),
    ("st-1045", "1045 Steel", &["1045", "1045 TGP", "Steel 1045"]),
    ("st-a36", "A36 Steel", &["A36", "A-36", "ASTM A36", "Steel A36"]),
    ("st-dom", "DOM Steel tubing", &["DOM", "DOM tubing", "DOM tube", "1026 DOM"]),
    ("st-4140", "4140 Steel", &["4140", "4140 annealed", "Steel 4140"]),
    ("st-4140-ph", "4140 Steel, pre-hard", &["4140 PH", "4140 PHT", "4140 HT", "4140 prehard", "4140 pre-hard", "4140 HTSR"]),
    ("st-4340", "4340 Steel", &["4340", "Steel 4340"]),
    ("st-8620", "8620 Steel", &["8620", "Steel 8620"]),
    ("ts-a2", "A2 Tool steel", &["A2", "A-2", "Tool steel A2"]),
    ("ts-d2", "D2 Tool steel", &["D2", "D-2", "Tool steel D2"]),
    ("ts-h13", "H13 Tool steel", &["H13", "H-13", "Tool steel H13"]),
    ("ts-o1", "O1 Tool steel", &["O1", "O-1", "Tool steel O1"]),
    ("ts-p20", "P20 Tool steel", &["P20", "P-20", "Tool steel P20"]),
    ("ts-s7", "S7 Tool steel", &["S7", "S-7", "Tool steel S7"]),
    ("ss-303", "303 Stainless", &["303", "303 SS", "Stainless 303", "Stainless steel 303"]),
    ("ss-304", "304 Stainless", &["304", "304L", "304/304L", "304 SS", "Stainless 304", "Stainless steel 304"]),
    ("ss-316", "316 Stainless", &["316", "316L", "316/316L", "316 SS", "Stainless 316", "Stainless steel 316"]),
    ("ss-17-4", "17-4 PH Stainless", &["17-4", "17-4 PH", "17-4PH", "17-4 SS", "Stainless 17-4"]),
    ("ss-416", "416 Stainless", &["416", "416 SS", "Stainless 416"]),
    ("ss-420", "420 Stainless", &["420", "420 SS", "Stainless 420"]),
    ("cu-brass-360", "360 Brass", &["Brass", "Brass 360", "C360", "C36000"]),
    ("cu-bronze-932", "932 Bearing bronze", &["Bronze", "Bronze 932", "C932", "C93200", "SAE 660", "660 Bronze"]),
    ("cu-bronze-954", "954 Aluminum bronze", &["Aluminum bronze", "Bronze 954", "C954", "C95400", "Ampco 18"]),
    ("cu-copper-110", "110 Copper", &["Copper", "Copper 110", "C110", "C11000"]),
    ("pl-acetal", "Acetal (Delrin)", &["Acetal", "Delrin", "POM", "Delrin 150"]),
    ("pl-acrylic", "Acrylic", &["Plexiglas", "PMMA", "Cast acrylic"]),
    ("pl-hdpe", "HDPE", &["High density polyethylene"]),
    ("pl-nylon", "Nylon", &["Nylon 101", "Nylon 6/6", "Nylon 66", "Nylon 6"]),
    ("pl-nylatron", "Nylatron", &["Nylatron GS", "Nylatron GSM"]),
    ("pl-peek", "PEEK", &[]),
    ("pl-polycarbonate", "Polycarbonate", &["Lexan", "Makrolon"]),
    ("pl-ptfe", "PTFE (Teflon)", &["PTFE", "Teflon"]),
    ("pl-pvc", "PVC", &["PVC type 1"]),
    ("pl-uhmw", "UHMW", &["UHMW-PE", "UHMWPE"]),
    ("pl-urethane", "Urethane", &["Polyurethane"]),
];

/// The built-in materials, by kind.
pub fn common() -> &'static Materials {
    static ALL: OnceLock<Materials> = OnceLock::new();
    ALL.get_or_init(|| Materials {
        materials: COMMON
            .iter()
            .map(|(id, name, aliases)| Material {
                id: (*id).into(),
                name: (*name).into(),
                group: material_group(name).map_or("", |(group, _)| group).into(),
                hardness: None,
                aliases: aliases.iter().map(|a| (*a).to_string()).collect(),
                source: String::new(),
                note: None,
                cutting: Vec::new(),
            })
            .collect(),
        ..Materials::default()
    })
}

/// The shop's material a setup's `id` means: its own, or the one it has for that common material.
pub fn of_shop<'a>(shop: &'a Materials, id: &str) -> Option<&'a Material> {
    shop.by_id(id).or_else(|| {
        let m = common().by_id(id)?;
        std::iter::once(&m.name).chain(&m.aliases).find_map(|n| shop.matching(n))
    })
}

/// The built-in materials the shop's file doesn't already name, by id, name or alias.
pub fn beside(shop: &Materials) -> Vec<&'static Material> {
    let words = |m: &Material| -> Vec<String> { std::iter::once(&m.name).chain(&m.aliases).map(|n| normalise(n)).collect() };
    let taken: std::collections::BTreeSet<String> = shop.materials.iter().flat_map(words).collect();
    common().materials.iter().filter(|m| shop.by_id(&m.id).is_none() && !words(m).iter().any(|w| taken.contains(w))).collect()
}

#[cfg(test)]
#[path = "common_tests.rs"]
mod tests;
