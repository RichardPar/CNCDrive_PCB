//! 3D milling from above: a model carved out of a block.

pub mod cam;
pub mod model;

use crate::flat::{ToolRef, Zero};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Direction {
    /// Finishing passes run along X.
    #[default]
    X,
    Y,
    /// Along X, then again along Y.
    Both,
    /// Around the outlines of the shapes, from the cleared floor upwards. For
    /// an end mill; roughing then finishes the floor.
    Around,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SolidSettings {
    /// The block on the table, mm.
    pub width: f64,
    pub height: f64,
    pub thickness: f64,
    pub zero: Zero,
    pub plate: f64,
    /// Least material left under the model, to hold it in the block.
    pub base: f64,
    /// How far the model's highest point is below the top of the block.
    pub sink: f64,
    /// Where the model's lower-left corner goes.
    pub offset_x: f64,
    pub offset_y: f64,
    pub scale: f64,
    /// Turns about X, then Y, then Z, in degrees.
    pub turn: [f64; 3],
    pub rough_tool: Option<ToolRef>,
    pub finish_tool: Option<ToolRef>,
    /// Most depth taken in one roughing level.
    pub stepdown: f64,
    /// Between roughing passes, % of the tool diameter.
    pub rough_stepover: f64,
    /// Left on by roughing for the finishing pass.
    pub allowance: f64,
    /// Between finishing passes, mm.
    pub finish_stepover: f64,
    pub direction: Direction,
}

impl Default for SolidSettings {
    fn default() -> Self {
        SolidSettings {
            width: 100.0,
            height: 80.0,
            thickness: 20.0,
            zero: Zero::Top,
            plate: 0.0,
            base: 1.0,
            sink: 0.0,
            offset_x: 8.0,
            offset_y: 8.0,
            scale: 1.0,
            turn: [0.0; 3],
            rough_tool: None,
            finish_tool: None,
            stepdown: 1.5,
            rough_stepover: 40.0,
            allowance: 0.3,
            finish_stepover: 0.3,
            direction: Direction::X,
        }
    }
}

impl SolidSettings {
    pub fn validate(&self) -> Result<(), String> {
        let check = |name: &str, v: f64, lo: f64, hi: f64| {
            (lo..=hi).contains(&v).then_some(()).ok_or(format!("{name} must be between {lo} and {hi}"))
        };
        check("stock width", self.width, 5.0, 3000.0)?;
        check("stock height", self.height, 5.0, 3000.0)?;
        check("stock thickness", self.thickness, 0.5, 300.0)?;
        check("touch plate thickness", self.plate, 0.0, 30.0)?;
        check("material left underneath", self.base, 0.0, 50.0)?;
        check("depth of the model's top", self.sink, 0.0, 100.0)?;
        check("offset X", self.offset_x, 0.0, 3000.0)?;
        check("offset Y", self.offset_y, 0.0, 3000.0)?;
        check("scale", self.scale, 0.001, 1000.0)?;
        for t in self.turn {
            check("turn", t, 0.0, 360.0)?;
        }
        check("depth per level", self.stepdown, 0.05, 20.0)?;
        check("roughing stepover", self.rough_stepover, 5.0, 50.0)?;
        check("material left for finishing", self.allowance, 0.0, 3.0)?;
        check("finishing stepover", self.finish_stepover, 0.05, 10.0)?;
        Ok(())
    }
}
