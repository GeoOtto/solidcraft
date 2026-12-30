//! Typed contracts for the setup template commands (`cam.setup.templates`,
//! `cam.setup.template_params`, `cam.setup.from_template`, `cam.setup.save_template`). A template is
//! a file in the fixture library folder's `templates/` folder; the commands read and check it.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// List the templates in a fixture library folder.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct SetupTemplatesParams {
    /// The fixture library folder's path.
    pub folder: String,
    /// Only this machine's templates, its first (the one a plain New Setup starts from) first.
    #[serde(default)]
    pub machine: Option<String>,
}

/// The templates, grouped by machine: in each machine, its `default` one first, then by name.
#[derive(Debug, Serialize, JsonSchema)]
pub struct SetupTemplates {
    #[schemars(with = "Vec<Value>")]
    pub templates: Vec<Value>,
    /// Files that could not be read, each with why; the rest are still listed.
    #[schemars(with = "Vec<Value>")]
    pub problems: Vec<Value>,
}

/// One template by id.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct SetupTemplateParams {
    /// The fixture library folder's path.
    pub folder: String,
    /// The template's id.
    pub template: String,
}

/// What a template fills a new setup with: the `cam.setup.create` parameters, the same choices as
/// a setup's JSON (for a form), and what could not be filled.
#[derive(Debug, Serialize, JsonSchema)]
pub struct SetupTemplateFill {
    #[schemars(with = "Value")]
    pub params: Value,
    #[schemars(with = "Value")]
    pub preview: Value,
    pub findings: Vec<String>,
}

/// Make a setup from a template; `setup` holds `cam.setup.create` parameters that win over it.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct SetupFromTemplateParams {
    /// The fixture library folder's path.
    pub folder: String,
    /// The template's id.
    pub template: String,
    #[serde(default)]
    #[schemars(with = "Option<Value>")]
    pub setup: Option<Value>,
}

/// The setup made, and what the template asked for that it could not have.
#[derive(Debug, Serialize, JsonSchema)]
pub struct SetupFromTemplate {
    pub setup: String,
    pub findings: Vec<String>,
}

/// Save a setup's choices as a template.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct SetupSaveTemplateParams {
    /// The fixture library folder's path.
    pub folder: String,
    /// The setup's id.
    pub setup: String,
    /// The template's name, as the list shows it ("UMC-500 A: V562M on riser").
    pub name: String,
    /// Its id (the file's name); made from the name when left out. Letters, digits and `-`.
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub notes: Option<String>,
    /// Make it the one a plain New Setup on its machine starts from.
    #[serde(default)]
    pub default: bool,
    /// Write over a template with the same id.
    #[serde(default)]
    pub replace: bool,
}

/// The template written.
#[derive(Debug, Serialize, JsonSchema)]
pub struct SetupTemplateSaved {
    pub template: String,
    pub replaced: bool,
    /// What the setup has that a template can't keep; each job sets it.
    pub left_out: Vec<TemplateLeaves>,
}

/// Something of a setup that belongs to its own design, so a template leaves it out.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TemplateLeaves {
    /// The stock is a body of the design, or what an earlier setup left.
    Stock,
    /// Where a stock of fixed sizes stands: its part couldn't be measured. It goes on the middle.
    StockPlace,
    /// What was changed of the stock in Design: the template takes its typed size.
    StockChanges,
    /// Fixtures modeled in the design.
    DesignFixtures,
    /// What a vise is joined to on the part or the stock.
    Joints,
    /// The material: each job has its own.
    Material,
    /// The zero is not on a fixture's named places or sides of the stock or the part.
    Zero,
}
