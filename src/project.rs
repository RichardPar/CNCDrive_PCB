//! Settings, loaded design files and placement of the design on the stock.

use crate::excellon::{self, DrillFile, Hole};
use crate::geom::{self, Bounds, Contour, Pt, Shapes};
use crate::gerber::{self, GerberLayer};
use serde::{Deserialize, Serialize};

pub const SUBSTRATES_MM: [f64; 9] = [0.4, 0.6, 0.8, 1.0, 1.2, 1.6, 2.0, 2.4, 3.2];
/// (ounces per square foot, micrometres)
pub const COPPER_UM: [(f64, f64); 4] = [(0.5, 17.5), (1.0, 35.0), (2.0, 70.0), (3.0, 105.0)];

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    Top,
    Bottom,
}

/// Shape of the cutout generated when there is no outline file.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AutoShape {
    Rectangle,
    Rounded,
    /// Follows the design (convex hull).
    Contour,
}

impl AutoShape {
    pub fn label(self) -> &'static str {
        match self {
            AutoShape::Rectangle => "rectangle",
            AutoShape::Rounded => "rounded rectangle",
            AutoShape::Contour => "contour",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    // Stock
    pub pcb_width: f64,
    pub pcb_height: f64,
    pub copper_um: f64,
    /// Nominal thickness of the blank, copper included, as it is sold. The
    /// name is from older saved settings.
    pub substrate_mm: f64,
    pub double_sided: bool,
    /// Drill holes for locating pins, so that a double-sided board can be flipped.
    pub align_holes: bool,
    pub align_dia: f64,
    /// From the board edge to a pin hole's centre.
    pub align_offset: f64,
    /// How far the pin holes go into the sacrificial board underneath.
    pub align_depth: f64,
    // Placement
    pub side: Side,
    pub rotation: u32,
    pub center: bool,
    pub offset_x: f64,
    pub offset_y: f64,
    // Isolation
    pub vbit_angle: f64,
    pub vbit_tip: f64,
    /// Depth cut beyond the copper thickness.
    pub extra_depth: f64,
    pub passes: u32,
    /// How many depths the V bit takes to reach full depth.
    pub iso_steps: u32,
    /// Copper left between the groove and the design's edge, to absorb a cut
    /// that comes out wider than calculated.
    pub iso_clearance: f64,
    /// Overlap between passes, percent of cut width.
    pub overlap: f64,
    pub iso_feed: f64,
    pub iso_plunge: f64,
    /// Spindle speed for end mills.
    pub spindle: u32,
    pub drill_spindle: u32,
    /// Spindle speed for the V bit.
    pub iso_spindle: u32,
    // Copper clearing
    pub clear_copper: bool,
    pub clear_tool: f64,
    pub clear_feed: f64,
    /// How much deeper than the copper the clearing end mill goes.
    pub clear_extra_depth: f64,
    // Drilling
    pub breakthrough: f64,
    pub drill_plunge: f64,
    pub peck: f64,
    /// Drill sizes on hand. Empty means "use the sizes in the file".
    pub drill_bits: Vec<f64>,
    // End mill (slots, large holes, cutout)
    pub mill_tool: f64,
    pub mill_holes_over: f64,
    pub mill_feed: f64,
    pub mill_plunge: f64,
    pub mill_step: f64,
    // Cutout
    pub cutout: bool,
    pub auto_shape: AutoShape,
    /// Gap between the outermost copper or hole and a generated board edge.
    pub auto_margin: f64,
    pub auto_radius: f64,
    /// Generate the outline even if an outline file is loaded.
    pub ignore_outline: bool,
    pub tabs: u32,
    pub tab_width: f64,
    pub tab_height: f64,
    pub safe_z: f64,
    /// Lift above the work when a job ends, to get the bit out of the collet.
    pub toolchange_z: f64,
    // Machine
    pub travel_x: f64,
    pub travel_y: f64,
    pub travel_z: f64,
    /// Size of the machine's bed; 0 where it is no more than the travel.
    #[serde(default)]
    pub bed_width: f64,
    #[serde(default)]
    pub bed_height: f64,
    /// Where the blank sits on the table. Only used to draw it.
    pub bed_center: bool,
    pub bed_x: f64,
    pub bed_y: f64,
    // Probing
    pub probe_spacing: f64,
    pub probe_margin: f64,
    pub probe_feed: f64,
    pub probe_depth: f64,
    pub probe_clearance: f64,
    /// Rise between grid points; smaller is faster.
    pub probe_lift: f64,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            pcb_width: 100.0,
            pcb_height: 70.0,
            copper_um: 35.0,
            substrate_mm: 1.6,
            double_sided: false,
            align_holes: true,
            align_dia: 3.175,
            align_offset: 5.0,
            align_depth: 4.0,
            // Home-milled boards are usually single-sided, copper on the bottom.
            side: Side::Bottom,
            rotation: 0,
            center: true,
            offset_x: 3.0,
            offset_y: 3.0,
            vbit_angle: 30.0,
            vbit_tip: 0.1,
            extra_depth: 0.03,
            passes: 2,
            iso_clearance: 0.05,
            iso_steps: 2,
            overlap: 30.0,
            iso_feed: 200.0,
            iso_plunge: 60.0,
            spindle: 10000,
            iso_spindle: 10000,
            drill_spindle: 10000,
            clear_copper: false,
            clear_tool: 1.0,
            clear_feed: 250.0,
            clear_extra_depth: 0.03,
            breakthrough: 0.3,
            drill_plunge: 80.0,
            peck: 0.5,
            drill_bits: vec![0.8],
            mill_tool: 1.0,
            mill_holes_over: 3.0,
            mill_feed: 120.0,
            mill_plunge: 50.0,
            mill_step: 0.4,
            cutout: true,
            auto_shape: AutoShape::Rectangle,
            auto_margin: 1.0,
            auto_radius: 3.0,
            ignore_outline: false,
            tabs: 4,
            tab_width: 3.0,
            tab_height: 0.6,
            safe_z: 2.0,
            toolchange_z: 20.0,
            // Genmitsu 3018-PRO
            travel_x: 300.0,
            travel_y: 180.0,
            travel_z: 45.0,
            bed_width: 0.0,
            bed_height: 0.0,
            bed_center: true,
            bed_x: 10.0,
            bed_y: 10.0,
            probe_spacing: 10.0,
            probe_margin: 2.0,
            probe_feed: 25.0,
            probe_depth: 2.0,
            probe_clearance: 1.5,
            probe_lift: 1.0,
        }
    }
}

impl Settings {
    pub fn copper_mm(&self) -> f64 {
        self.copper_um / 1000.0
    }
    pub fn board_thickness(&self) -> f64 {
        self.substrate_mm
    }
    pub fn iso_depth(&self) -> f64 {
        self.copper_mm() + self.extra_depth
    }
    pub fn clear_depth(&self) -> f64 {
        self.copper_mm() + self.clear_extra_depth
    }
    /// Width of the groove the V bit cuts at isolation depth.
    pub fn cut_width(&self) -> f64 {
        self.vbit_tip + 2.0 * self.iso_depth() * (self.vbit_angle.to_radians() / 2.0).tan()
    }

    pub fn validate(&self) -> Result<(), String> {
        let ranges: &[(&str, f64, f64, f64)] = &[
            ("PCB width", self.pcb_width, 5.0, 1000.0),
            ("PCB height", self.pcb_height, 5.0, 1000.0),
            ("copper thickness", self.copper_um, 5.0, 300.0),
            ("board thickness", self.substrate_mm, 0.1, 10.0),
            ("pin hole diameter", self.align_dia, 0.5, 6.0),
            ("pin hole distance", self.align_offset, 1.0, 50.0),
            ("pin hole depth", self.align_depth, 0.5, 15.0),
            ("offset X", self.offset_x, -1000.0, 1000.0),
            ("gap beside copper", self.iso_clearance, 0.0, 1.0),
            ("V bit depth steps", self.iso_steps as f64, 1.0, 10.0),
            ("offset Y", self.offset_y, -1000.0, 1000.0),
            ("V bit angle", self.vbit_angle, 5.0, 150.0),
            ("V bit tip", self.vbit_tip, 0.0, 3.0),
            ("extra depth", self.extra_depth, 0.0, 0.5),
            ("passes", self.passes as f64, 1.0, 20.0),
            ("overlap", self.overlap, 0.0, 90.0),
            ("isolation feed", self.iso_feed, 1.0, 3000.0),
            ("isolation plunge", self.iso_plunge, 1.0, 1000.0),
            ("clearing tool", self.clear_tool, 0.2, 10.0),
            ("clearing feed", self.clear_feed, 1.0, 3000.0),
            ("clearing depth past copper", self.clear_extra_depth, 0.0, 0.5),
            ("breakthrough", self.breakthrough, 0.0, 2.0),
            ("drill plunge", self.drill_plunge, 1.0, 1000.0),
            ("drill step depth", self.peck, 0.1, 10.0),
            ("end mill", self.mill_tool, 0.2, 10.0),
            ("mill holes over", self.mill_holes_over, 0.2, 100.0),
            ("mill feed", self.mill_feed, 1.0, 3000.0),
            ("mill plunge", self.mill_plunge, 1.0, 1000.0),
            ("mill depth per pass", self.mill_step, 0.05, 3.0),
            ("cutout margin", self.auto_margin, 0.2, 50.0),
            ("corner radius", self.auto_radius, 0.0, 30.0),
            ("tab width", self.tab_width, 0.0, 20.0),
            ("tab height", self.tab_height, 0.0, 5.0),
            ("safe Z", self.safe_z, 0.5, 30.0),
            ("tool change lift", self.toolchange_z, 0.0, 200.0),
            ("travel X", self.travel_x, 10.0, 3000.0),
            ("travel Y", self.travel_y, 10.0, 3000.0),
            ("bed width", self.bed_width, 0.0, 3000.0),
            ("bed height", self.bed_height, 0.0, 3000.0),
            ("position on table X", self.bed_x, 0.0, 3000.0),
            ("position on table Y", self.bed_y, 0.0, 3000.0),
            ("travel Z", self.travel_z, 5.0, 500.0),
            ("probe spacing", self.probe_spacing, 2.0, 100.0),
            ("probe margin", self.probe_margin, 0.0, 50.0),
            ("probe feed", self.probe_feed, 1.0, 200.0),
            ("probe depth", self.probe_depth, 0.2, 10.0),
            ("probe clearance", self.probe_clearance, 0.2, 15.0),
            ("probe lift", self.probe_lift, 0.2, 5.0),
        ];
        for &(name, v, lo, hi) in ranges {
            if !v.is_finite() || v < lo || v > hi {
                return Err(format!("{name} must be between {lo} and {hi}"));
            }
        }
        if ![0, 90, 180, 270].contains(&self.rotation) {
            return Err("rotation must be 0, 90, 180 or 270".into());
        }
        if self.tabs > 32 {
            return Err("at most 32 tabs".into());
        }
        if self.drill_bits.iter().any(|d| !d.is_finite() || *d < 0.1 || *d > 10.0) {
            return Err("drill bit sizes must be between 0.1 and 10 mm".into());
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    TopCopper,
    BottomCopper,
    Outline,
    Drill,
    Ignore,
}

#[derive(Debug, Clone)]
pub enum Content {
    Gerber(GerberLayer),
    Drill(DrillFile),
}

#[derive(Debug, Clone)]
pub struct DesignFile {
    pub name: String,
    pub role: Role,
    pub content: Content,
}

impl DesignFile {
    pub fn load(name: &str, text: &str) -> Result<DesignFile, String> {
        let lower = name.to_lowercase();
        let is_drill = text.lines().take(40).any(|l| l.trim() == "M48");
        if is_drill {
            let d = excellon::parse(text)?;
            return Ok(DesignFile { name: name.into(), role: Role::Drill, content: Content::Drill(d) });
        }
        let g = gerber::parse(text)?;
        let role = guess_role(&lower, g.function.as_deref());
        Ok(DesignFile { name: name.into(), role, content: Content::Gerber(g) })
    }

    pub fn warnings(&self) -> &[String] {
        match &self.content {
            Content::Gerber(g) => &g.warnings,
            Content::Drill(d) => &d.warnings,
        }
    }
}

fn guess_role(name: &str, function: Option<&str>) -> Role {
    if let Some(f) = function {
        if f.starts_with("Copper") {
            if f.contains(",Top") {
                return Role::TopCopper;
            }
            if f.contains(",Bot") {
                return Role::BottomCopper;
            }
            return Role::Ignore;
        }
        return if f.starts_with("Profile") { Role::Outline } else { Role::Ignore };
    }
    let has = |pats: &[&str]| pats.iter().any(|p| name.contains(p));
    let ext = name.rsplit('.').next().unwrap_or("");
    if ext == "gtl" || has(&["f_cu", "f.cu", "top_copper", "copper_top", "toplayer"]) {
        Role::TopCopper
    } else if ext == "gbl" || has(&["b_cu", "b.cu", "bottom_copper", "copper_bottom", "bottomlayer"]) {
        Role::BottomCopper
    } else if matches!(ext, "gko" | "gm1" | "gml") || has(&["edge_cuts", "edge.cuts", "outline", "profile"]) {
        Role::Outline
    } else {
        Role::Ignore
    }
}

/// Maps design coordinates onto the stock: rotate, mirror, then translate.
#[derive(Debug, Clone, Copy)]
pub struct Transform {
    rotation: u32,
    mirror: bool,
    shift: Pt,
}

impl Transform {
    fn orient(&self, p: Pt) -> Pt {
        let p = match self.rotation {
            90 => [-p[1], p[0]],
            180 => [-p[0], -p[1]],
            270 => [p[1], -p[0]],
            _ => p,
        };
        if self.mirror { [-p[0], p[1]] } else { p }
    }
    pub fn point(&self, p: Pt) -> Pt {
        let p = self.orient(p);
        [p[0] + self.shift[0], p[1] + self.shift[1]]
    }
    pub fn contour(&self, c: &[Pt]) -> Contour {
        let mut out: Contour = c.iter().map(|&p| self.point(p)).collect();
        // Mirroring flips winding; restore it.
        if self.mirror {
            out.reverse();
        }
        out
    }
    pub fn shapes(&self, s: &Shapes) -> Shapes {
        s.iter().map(|sh| sh.iter().map(|c| self.contour(c)).collect()).collect()
    }
}

/// The design positioned on the stock, in machine work coordinates.
/// X0 Y0 is the lower-left corner of the stock as it sits on the bed.
#[derive(Debug, Clone, Default)]
pub struct Placed {
    pub copper: Shapes,
    pub outline: Vec<Vec<Pt>>,
    pub holes: Vec<Hole>,
    pub bounds: Option<Bounds>,
    /// `outline` was made here rather than read from a file.
    pub generated_outline: bool,
    /// Locating pin holes. Flipping the blank left to right maps them onto
    /// each other, so both sides use the same pins.
    pub align: Vec<Pt>,
    pub warnings: Vec<String>,
}

impl Placed {
    /// The rectangle the tools actually cut into on this side: copper to be
    /// isolated, holes, and the cutout. This is what needs probing.
    pub fn cut_area(&self, s: &Settings) -> Option<Bounds> {
        let mut area = Bounds::empty();
        let mut add = |p: Pt, r: f64| {
            area.add([p[0] - r, p[1] - r]);
            area.add([p[0] + r, p[1] + r]);
        };
        let groove = s.iso_clearance + s.cut_width() * s.passes as f64;
        geom::shapes_points(&self.copper).for_each(|p| add(p, groove));
        for h in &self.holes {
            std::iter::once(h.at).chain(h.to).for_each(|p| add(p, h.dia / 2.0));
        }
        if s.cutout {
            self.outline.iter().flatten().for_each(|&p| add(p, s.mill_tool));
        }
        // Clearing works right across the board.
        if s.clear_copper && !self.copper.is_empty() {
            self.bounds.iter().for_each(|b| {
                add(b.min, 0.0);
                add(b.max, 0.0);
            });
        }
        (!area.is_empty()).then_some(area)
    }
}

pub fn place(files: &[DesignFile], s: &Settings) -> Placed {
    let want = match s.side {
        Side::Top => Role::TopCopper,
        Side::Bottom => Role::BottomCopper,
    };
    let mut t = Transform { rotation: s.rotation, mirror: s.side == Side::Bottom, shift: [0.0, 0.0] };

    // The bounding box of every used layer keeps both sides registered.
    let mut outline_b = Bounds::empty();
    let mut all_b = Bounds::empty();
    for f in files.iter().filter(|f| f.role != Role::Ignore) {
        match &f.content {
            Content::Gerber(g) => {
                if f.role == Role::Outline {
                    g.strokes.iter().flatten().for_each(|&p| outline_b.add(t.orient(p)));
                } else {
                    crate::geom::shapes_points(&g.shapes).for_each(|p| all_b.add(t.orient(p)));
                }
            }
            Content::Drill(d) => {
                // Include the whole hole, not just its centre.
                for h in &d.holes {
                    let r = h.dia / 2.0;
                    for p in std::iter::once(h.at).chain(h.to) {
                        let [x, y] = t.orient(p);
                        all_b.add([x - r, y - r]);
                        all_b.add([x + r, y + r]);
                    }
                }
            }
        }
    }
    let use_file = !s.ignore_outline && !outline_b.is_empty();
    // Without an outline file the board edge is the design plus the margin.
    let grow = auto_grow(s);
    let design = if use_file {
        outline_b
    } else if s.cutout && !all_b.is_empty() {
        Bounds {
            min: [all_b.min[0] - grow, all_b.min[1] - grow],
            max: [all_b.max[0] + grow, all_b.max[1] + grow],
        }
    } else {
        all_b
    };
    let mut placed = Placed::default();
    if design.is_empty() {
        return placed;
    }
    let stock = [s.pcb_width, s.pcb_height];
    let size = [design.width(), design.height()];
    for i in 0..2 {
        let at = if s.center {
            (stock[i] - size[i]) / 2.0
        } else if i == 0 && s.double_sided && s.side == Side::Bottom {
            // The offset is set looking at the top; flipping moves it across.
            stock[0] - s.offset_x - size[0]
        } else {
            [s.offset_x, s.offset_y][i]
        };
        t.shift[i] = at - design.min[i];
    }
    let bounds = Bounds::of([t.shift_only(design.min), t.shift_only(design.max)]);
    if bounds.min[0] < -1e-6
        || bounds.min[1] < -1e-6
        || bounds.max[0] > stock[0] + 1e-6
        || bounds.max[1] > stock[1] + 1e-6
    {
        placed.warnings.push(format!(
            "The design ({:.1} × {:.1} mm) does not fit on the {} × {} mm PCB at this position.",
            size[0], size[1], s.pcb_width, s.pcb_height
        ));
    }
    placed.bounds = Some(bounds);
    if s.double_sided && s.align_holes {
        match pin_holes(bounds, s) {
            Some(holes) => placed.align = holes.to_vec(),
            None => placed.warnings.push(
                "No room on the PCB for the pin holes. Leave a wider margin above and below the design, or at both sides."
                    .into(),
            ),
        }
    }

    let mut copper = Vec::new();
    for f in files.iter() {
        match (&f.content, f.role) {
            (Content::Gerber(g), r) if r == want => {
                copper.extend(t.shapes(&g.shapes).into_iter().flatten());
            }
            (Content::Gerber(g), Role::Outline) if use_file => {
                placed.outline.extend(g.strokes.iter().map(|c| c.iter().map(|&p| t.point(p)).collect()));
            }
            (Content::Drill(d), Role::Drill) => {
                placed.holes.extend(d.holes.iter().map(|h| Hole {
                    at: t.point(h.at),
                    to: h.to.map(|p| t.point(p)),
                    dia: h.dia,
                }));
            }
            _ => {}
        }
    }
    if !use_file && s.cutout {
        let loop_ = auto_outline(files, &t, s, bounds);
        if let Some(&first) = loop_.first() {
            placed.outline = vec![loop_.into_iter().chain([first]).collect()];
            placed.generated_outline = true;
        }
    }
    placed.copper = crate::geom::union(&copper);
    if placed.copper.is_empty() && files.iter().any(|f| matches!(f.role, Role::TopCopper | Role::BottomCopper)) {
        placed.warnings.push("There is no copper layer loaded for the selected side.".into());
    }
    placed
}

/// Offsets that put a newly loaded design by work zero rather than in the
/// middle of the blank, leaving 2 mm of blank outside the cutout. A design that
/// only just fits stays centred along the tight axis. One that does not fit at
/// all gets the usual margin, ready for the blank size to be corrected.
pub fn offsets_near_zero(files: &[DesignFile], s: &Settings) -> Option<Pt> {
    let centred = place(files, &Settings { center: true, ..s.clone() }).bounds?;
    let near = |margin: [f64; 2]| {
        [0, 1].map(|i| if centred.min[i] < -1e-6 { margin[i] } else { margin[i].min(centred.min[i]).max(0.0) })
    };
    let edge = 2.0 + if s.cutout { s.mill_tool } else { 0.0 };
    if !(s.double_sided && s.align_holes) {
        return Some(near([edge, edge]));
    }
    // Pin holes go below the board if they can, otherwise at both sides.
    let room = (pin_gap(s) + s.align_dia / 2.0).max(edge);
    let fits = |at: Pt| {
        let trial = Settings { center: false, offset_x: at[0], offset_y: at[1], ..s.clone() };
        !place(files, &trial).align.is_empty()
    };
    [near([edge, room]), near([room, edge])].into_iter().find(|&at| fits(at)).or(Some(near([edge, edge])))
}

/// From the board edge to a pin hole's centre, clear of the cutout's groove.
fn pin_gap(s: &Settings) -> f64 {
    let r = s.align_dia / 2.0;
    s.align_offset.max(r + if s.cutout { s.mill_tool + 0.5 } else { 0.5 })
}

/// Two pin holes clear of the board: above and below on the flip axis if there
/// is room, otherwise one each side, mirrored about it.
fn pin_holes(b: Bounds, s: &Settings) -> Option<[Pt; 2]> {
    let r = s.align_dia / 2.0;
    let gap = pin_gap(s);
    let axis = s.pcb_width / 2.0;
    let fits = |p: Pt| {
        p[0] - r >= 0.0 && p[1] - r >= 0.0 && p[0] + r <= s.pcb_width && p[1] + r <= s.pcb_height
    };
    let upright = [[axis, b.min[1] - gap], [axis, b.max[1] + gap]];
    let reach = (axis - b.min[0]).max(b.max[0] - axis) + gap;
    let middle = (b.min[1] + b.max[1]) / 2.0;
    let sideways = [[axis - reach, middle], [axis + reach, middle]];
    [upright, sideways].into_iter().find(|pair| pair.iter().all(|&p| fits(p)))
}

/// How far the edge of a generated rectangle sits outside the features.
fn auto_grow(s: &Settings) -> f64 {
    let (m, r) = (s.auto_margin, s.auto_radius);
    if s.auto_shape == AutoShape::Rounded && r > m {
        // Far enough out that a feature in the very corner keeps the margin.
        r - (r - m) / std::f64::consts::SQRT_2
    } else {
        m
    }
}

/// A board edge around every copper layer and hole, so both sides match.
fn auto_outline(files: &[DesignFile], t: &Transform, s: &Settings, b: Bounds) -> Contour {
    match s.auto_shape {
        AutoShape::Rectangle => vec![b.min, [b.max[0], b.min[1]], b.max, [b.min[0], b.max[1]]],
        AutoShape::Rounded => {
            let r = s.auto_radius.min(b.width() / 2.0).min(b.height() / 2.0);
            let mut corners = Vec::new();
            for x in [b.min[0] + r, b.max[0] - r] {
                for y in [b.min[1] + r, b.max[1] - r] {
                    corners.extend(geom::circle([x, y], r));
                }
            }
            geom::convex_hull(corners)
        }
        AutoShape::Contour => {
            let mut points = Vec::new();
            for f in files.iter().filter(|f| f.role != Role::Ignore && f.role != Role::Outline) {
                match &f.content {
                    Content::Gerber(g) => points.extend(geom::shapes_points(&g.shapes).map(|p| t.point(p))),
                    Content::Drill(d) => {
                        for h in &d.holes {
                            for at in std::iter::once(h.at).chain(h.to) {
                                points.extend(geom::circle(t.point(at), h.dia / 2.0));
                            }
                        }
                    }
                }
            }
            let hull = geom::convex_hull(points);
            let grown = geom::offset(&vec![vec![hull]], s.auto_margin);
            grown.into_iter().next().and_then(|shape| shape.into_iter().next()).unwrap_or_default()
        }
    }
}

impl Transform {
    /// Translate a point that has already been oriented.
    fn shift_only(&self, p: Pt) -> Pt {
        [p[0] + self.shift[0], p[1] + self.shift[1]]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thickness_and_width() {
        let s = Settings::default();
        assert!((s.iso_depth() - 0.065).abs() < 1e-9);
        assert!((s.cut_width() - (0.1 + 0.13 * 15f64.to_radians().tan())).abs() < 1e-9);
        assert!((s.board_thickness() - 1.6).abs() < 1e-9);
        assert!(s.validate().is_ok());
    }

    #[test]
    fn placement_centres_and_mirrors() {
        let drill = DesignFile::load("a.drl", "M48\nMETRIC\nT1C1.0\n%\nT1\nX10.0Y10.0\nX30.0Y20.0\nM30\n").unwrap();
        let mut s = Settings { pcb_width: 50.0, pcb_height: 40.0, side: Side::Top, ..Settings::default() };
        let p = place(std::slice::from_ref(&drill), &s);
        assert_eq!(p.holes[0].at, [15.0, 15.0]);
        assert_eq!(p.holes[1].at, [35.0, 25.0]);
        s.side = Side::Bottom;
        let p = place(&[drill], &s);
        assert_eq!(p.holes[0].at, [35.0, 15.0]);
        assert_eq!(p.holes[1].at, [15.0, 25.0]);
    }

    #[test]
    fn outline_is_generated_when_missing() {
        // Holes at opposite corners and one in a third corner.
        let drill = DesignFile::load(
            "a.drl",
            "M48\nMETRIC\nT1C1.0\n%\nT1\nX0.0Y0.0\nX30.0Y0.0\nX30.0Y20.0\nM30\n",
        )
        .unwrap();
        let files = [drill];
        let base = Settings { pcb_width: 60.0, pcb_height: 50.0, auto_margin: 2.0, ..Settings::default() };
        for shape in [AutoShape::Rectangle, AutoShape::Rounded, AutoShape::Contour] {
            let s = Settings { auto_shape: shape, auto_radius: 6.0, ..base.clone() };
            let p = place(&files, &s);
            assert!(p.generated_outline, "{shape:?}");
            let edge = &p.outline[0];
            assert_eq!(edge.first(), edge.last());
            // Every hole edge keeps at least the margin from the board edge.
            for h in &p.holes {
                let nearest = edge
                    .windows(2)
                    .map(|w| {
                        let (a, b) = (w[0], w[1]);
                        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
                        let t = (((h.at[0] - a[0]) * dx + (h.at[1] - a[1]) * dy) / (dx * dx + dy * dy).max(1e-12))
                            .clamp(0.0, 1.0);
                        geom::dist(h.at, [a[0] + t * dx, a[1] + t * dy])
                    })
                    .fold(f64::MAX, f64::min);
                assert!(nearest - h.dia / 2.0 >= 2.0 - 0.02, "{shape:?}: {nearest}");
            }
        }
        let off = Settings { cutout: false, ..base };
        assert!(place(&files, &off).outline.is_empty());
    }

    #[test]
    fn outline_file_wins_unless_ignored() {
        let edge = DesignFile::load(
            "x.gm1",
            "%FSLAX46Y46*%\n%MOMM*%\n%ADD10C,0.1*%\nD10*\nX0Y0D02*\nX20000000D01*\nY10000000D01*\nX0D01*\nY0D01*\nM02*\n",
        )
        .unwrap();
        let files = [edge];
        assert!(!place(&files, &Settings::default()).generated_outline);
        // Ignoring it leaves nothing to draw an outline around.
        let s = Settings { ignore_outline: true, ..Settings::default() };
        assert!(place(&files, &s).outline.is_empty());
    }

    #[test]
    fn pin_holes_survive_the_flip() {
        let drill = DesignFile::load("a.drl", "M48\nMETRIC\nT1C1.0\n%\nT1\nX0.0Y0.0\nX30.0Y10.0\nM30\n").unwrap();
        let files = [drill];
        // Off centre on a wide blank, then with no room above and below.
        for (width, height) in [(80.0, 60.0), (80.0, 14.0)] {
            let top = Settings {
                pcb_width: width,
                pcb_height: height,
                double_sided: true,
                center: false,
                offset_x: 12.0,
                offset_y: (height - 11.0) / 2.0,
                side: Side::Top,
                cutout: false,
                align_offset: 4.0,
                ..Settings::default()
            };
            let bottom = Settings { side: Side::Bottom, ..top.clone() };
            let (a, b) = (place(&files, &top), place(&files, &bottom));
            let flip = |p: Pt| [width - p[0], p[1]];
            assert_eq!(a.align.len(), 2, "{height}");
            // The pins stay put, and each design hole lands on its own mirror image.
            for p in &a.align {
                assert!(b.align.iter().any(|q| geom::dist(*q, flip(*p)) < 1e-9));
                assert!(b.align.iter().any(|q| geom::dist(*q, *p) < 1e-9));
            }
            for (x, y) in a.holes.iter().zip(&b.holes) {
                assert!(geom::dist(y.at, flip(x.at)) < 1e-9);
            }
        }
        let crowded = Settings { pcb_width: 32.0, pcb_height: 12.0, double_sided: true, ..Settings::default() };
        let p = place(&files, &crowded);
        assert!(p.align.is_empty() && p.warnings.iter().any(|w| w.contains("pin holes")));
    }

    #[test]
    fn a_loaded_design_goes_near_work_zero() {
        let drill = DesignFile::load("a.drl", "M48\nMETRIC\nT1C1.0\n%\nT1\nX0.0Y0.0\nX30.0Y10.0\nM30\n").unwrap();
        let files = [drill];
        let near = |s: &Settings| {
            let at = offsets_near_zero(&files, s).unwrap();
            let moved = Settings { center: false, offset_x: at[0], offset_y: at[1], ..s.clone() };
            (at, place(&files, &moved))
        };
        assert_eq!(near(&Settings::default()).0, [3.0, 3.0]);
        // Too wide for the margin: centred across, still near zero the other way.
        let tight = Settings { pcb_width: 34.0, ..Settings::default() };
        let (at, placed) = near(&tight);
        assert!(at[0] < 3.0 && at[1] == 3.0 && placed.warnings.is_empty(), "{at:?}");
        // Bigger than the blank: the margin still holds once the size is corrected.
        assert_eq!(near(&Settings { pcb_width: 20.0, ..Settings::default() }).0, [3.0, 3.0]);
        // Double-sided boards need room for the pins, on either side.
        for side in [Side::Top, Side::Bottom] {
            let s = Settings { double_sided: true, side, ..Settings::default() };
            let (at, placed) = near(&s);
            // Far enough up for a 3.175 mm pin below the board.
            assert_eq!(at, [3.0, 6.5875]);
            assert_eq!(placed.align.len(), 2);
        }
    }

    #[test]
    fn roles() {
        assert_eq!(guess_role("x-f_cu.gbr", None), Role::TopCopper);
        assert_eq!(guess_role("x.gbl", None), Role::BottomCopper);
        assert_eq!(guess_role("x.gbr", Some("Profile,NP")), Role::Outline);
        assert_eq!(guess_role("x.gbr", Some("Soldermask,Top")), Role::Ignore);
    }
}
