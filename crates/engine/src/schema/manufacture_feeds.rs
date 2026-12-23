//! Typed contract for `cam.feeds.suggest`: what the shop's speeds-and-feeds table would give.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Ask what the shop's table would give, for an operation of the program (`operation`), or for one
/// not made yet (`setup`, `tool` and, when there is one, `strategy`). Fields given beside `operation` replace its own.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct FeedsSuggestParams {
    /// The folder holding `shop-feeds.json` (beside the tool libraries). Blank, or a folder that
    /// can't be reached, gives the tool's own speeds and feeds or built-in starting values, and
    /// `folder` in the answer says which it was.
    #[serde(default)]
    pub folder: String,
    #[serde(default)]
    pub operation: Option<String>,
    #[serde(default)]
    pub setup: Option<String>,
    /// A tool id of the program, or a whole tool in the CAM model's form (one being edited).
    #[serde(default)]
    #[schemars(with = "Option<Value>")]
    pub tool: Option<Value>,
    /// The strategy's tag, for example `adaptive2d`. Left out for a tool on its own: holes for a
    /// drill and the like, 2D milling for the rest.
    #[serde(default)]
    pub strategy: Option<String>,
}

/// What the table gives, in mm, mm/min, m/min and rpm. Speeds and feeds are always there; the
/// steps only where the table has them.
#[derive(Debug, Serialize, JsonSchema)]
pub struct FeedsSuggested {
    /// The table's material group and hardness band; none when it does not know the material.
    pub material_group: Option<String>,
    pub band: Option<String>,
    /// The table's words for the tool and the kind of cut.
    pub tool_kind: String,
    pub cut: String,
    /// Each `{field, value, from}`; `from.kind` is shop_row, nearest_diameter, tool_preset,
    /// materials_file or built_in, with its words in `row`, `name`, `material` or `why`. From a row, `why` beside it is the
    /// row's `{tool_kind, diameter, material, parts}`: its tool, size in mm, material and how many
    /// of the shop's parts it was read from.
    #[schemars(with = "Vec<Value>")]
    pub values: Vec<Value>,
    /// m/min.
    pub surface_speed: f64,
    /// mm, per tooth or per revolution as `chip_is` says.
    pub chip: f64,
    /// `per_tooth` or `per_rev`.
    pub chip_is: String,
    /// mm for each turn: the feed that goes with a speed typed by hand.
    pub feed_per_rev: f64,
    /// `read`, `not_set` (no folder was given) or `unreachable` (it isn't there now).
    pub folder: String,
    pub notes: Vec<String>,
}
