//! Flat milling: the stock, what each layer of a drawing should have done to
//! it, and where the drawing sits.

pub mod cam;
pub mod dxf;
pub mod svg;

use crate::geom::{Bounds, Pt};
use crate::store::Kind;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use svg::{Drawing, Path};

/// Settings kept for layer names no longer in use are dropped beyond this many.
const MAX_REMEMBERED: usize = 500;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Cut {
    #[default]
    Ignore,
    /// Run round outside the line, leaving the shape its drawn size.
    Outside,
    /// Run round inside the line, leaving the opening its drawn size.
    Inside,
    /// Follow the line with the middle of the tool.
    Online,
    Pocket,
    Engrave,
    Drill,
}

impl Cut {
    /// Whether "right through" means anything for this cut.
    pub fn can_go_through(self) -> bool {
        matches!(self, Cut::Outside | Cut::Inside | Cut::Online | Cut::Drill)
    }
}

/// Which part of a thickly drawn closed line is the shape meant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Edge {
    /// The edge of the line nearer the middle of the shape it encloses.
    Inside,
    #[default]
    Centre,
    Outside,
}

/// What work Z zero is set on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Zero {
    /// The bed the material lies on; the material's top is `thickness` above.
    #[default]
    Spoilboard,
    /// The top of the material.
    Top,
}

/// An entry in the tool list.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ToolRef {
    pub kind: Kind,
    pub dia: f64,
    #[serde(default)]
    pub angle: f64,
}

/// What is done to one layer. Speeds belong to the tool, not here.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LayerSettings {
    pub cut: Cut,
    pub edge: Edge,
    pub tool: Option<ToolRef>,
    /// Below the top of the material, mm.
    pub depth: f64,
    /// Cut right through instead, however thick the material is.
    pub through: bool,
    /// Most taken in one pass, mm.
    pub step: f64,
    /// Sideways step between pocket passes, % of the tool diameter.
    pub stepover: f64,
    pub tabs: u32,
    pub tab_width: f64,
    pub tab_height: f64,
}

impl Default for LayerSettings {
    fn default() -> Self {
        LayerSettings {
            cut: Cut::Ignore,
            edge: Edge::Centre,
            tool: None,
            depth: 3.0,
            through: false,
            step: 1.0,
            stepover: 40.0,
            tabs: 4,
            tab_width: 4.0,
            tab_height: 1.5,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FlatSettings {
    /// The material on the table, mm.
    pub width: f64,
    pub height: f64,
    /// Of the material, at its highest point if it is warped.
    pub thickness: f64,
    pub zero: Zero,
    /// How far a cut right through goes into the spoilboard.
    pub breakthrough: f64,
    /// Where the lower-left corner of the drawn shapes goes.
    pub offset_x: f64,
    pub offset_y: f64,
    /// Anticlockwise, in degrees.
    pub rotation: f64,
    /// Size on the material over size as drawn.
    pub scale: f64,
    /// Thickness of the plate used when probing Z zero; 0 for metal stock.
    pub plate: f64,
    /// By layer name, so that loading a drawing again restores them.
    pub layers: BTreeMap<String, LayerSettings>,
}

impl Default for FlatSettings {
    fn default() -> Self {
        FlatSettings {
            width: 200.0,
            height: 150.0,
            thickness: 6.0,
            zero: Zero::Spoilboard,
            breakthrough: 0.3,
            offset_x: 5.0,
            offset_y: 5.0,
            rotation: 0.0,
            scale: 1.0,
            plate: 0.0,
            layers: BTreeMap::new(),
        }
    }
}

impl FlatSettings {
    pub fn validate(&self) -> Result<(), String> {
        let check = |name: &str, v: f64, lo: f64, hi: f64| {
            (lo..=hi).contains(&v).then_some(()).ok_or(format!("{name} must be between {lo} and {hi}"))
        };
        check("stock width", self.width, 5.0, 3000.0)?;
        check("stock height", self.height, 5.0, 3000.0)?;
        check("stock thickness", self.thickness, 0.1, 100.0)?;
        check("breakthrough", self.breakthrough, 0.0, 5.0)?;
        check("offset X", self.offset_x, -3000.0, 3000.0)?;
        check("offset Y", self.offset_y, -3000.0, 3000.0)?;
        check("touch plate thickness", self.plate, 0.0, 30.0)?;
        check("rotation", self.rotation, 0.0, 360.0)?;
        check("scale", self.scale, 0.01, 100.0)?;
        if self.layers.len() > MAX_REMEMBERED {
            return Err("too many layers remembered".into());
        }
        for l in self.layers.values() {
            check("depth", l.depth, 0.05, 100.0)?;
            check("depth per pass", l.step, 0.05, 20.0)?;
            check("stepover", l.stepover, 5.0, 50.0)?;
            check("tabs", l.tabs as f64, 0.0, 50.0)?;
            check("tab width", l.tab_width, 0.0, 50.0)?;
            check("tab height", l.tab_height, 0.0, 50.0)?;
        }
        Ok(())
    }

    /// How deep a layer is cut, below the top.
    pub fn depth(&self, layer: &LayerSettings) -> f64 {
        if layer.through && layer.cut.can_go_through() { self.thickness + self.breakthrough } else { layer.depth }
    }

    pub fn layer(&self, name: &str) -> LayerSettings {
        self.layers.get(name).copied().unwrap_or_default()
    }
}

/// The drawing scaled, turned and moved onto the stock: the paths of each layer, and
/// the area they cover.
pub fn place(drawing: &Drawing, s: &FlatSettings) -> (Vec<Vec<Path>>, Option<Bounds>) {
    // Exact for quarter turns, which are the usual ones.
    let (sin, cos) = match s.rotation {
        90.0 => (1.0, 0.0),
        180.0 => (0.0, -1.0),
        270.0 => (-1.0, 0.0),
        r => r.to_radians().sin_cos(),
    };
    let turn = |p: Pt| {
        let [x, y] = [p[0] * s.scale, p[1] * s.scale];
        [x * cos - y * sin, x * sin + y * cos]
    };
    let mut layers: Vec<Vec<Path>> = drawing
        .layers
        .iter()
        .map(|l| {
            let moved = |p: &Path| Path {
                points: p.points.iter().map(|&q| turn(q)).collect(),
                closed: p.closed,
                width: p.width * s.scale,
            };
            l.paths.iter().map(moved).collect()
        })
        .collect();
    // Hidden layers do not decide where the rest goes.
    let points = layers.iter().zip(&drawing.layers).filter(|l| !l.1.hidden).flat_map(|l| l.0.iter());
    let b = Bounds::of(points.flat_map(|p| p.points.iter().copied()));
    if b.min[0] > b.max[0] {
        return (layers, None);
    }
    let shift = [s.offset_x - b.min[0], s.offset_y - b.min[1]];
    for p in layers.iter_mut().flatten().flat_map(|p| p.points.iter_mut()) {
        *p = [p[0] + shift[0], p[1] + shift[1]];
    }
    let placed = Bounds { min: [s.offset_x, s.offset_y], max: [b.max[0] + shift[0], b.max[1] + shift[1]] };
    (layers, Some(placed))
}
