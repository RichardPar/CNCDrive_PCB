//! A spoilboard: cut a new one out of a sheet, flatten it and put a grid of
//! holes in it, and whether the machine can do that.

use crate::cam::{self, Operation, P3};
use crate::flat::ToolRef;
use crate::geom::{self, Pt};
use crate::project::Settings;
use crate::solid::cam::{Check, Verdict};
use crate::store::{Kind, Tool};
use serde::{Deserialize, Serialize};
use std::f64::consts::TAU;

const MAX_HOLES: usize = 2000;
const MAX_BOLTS: usize = 200;

/// A new board, cut out of a sheet lying on the old one, with four holes to
/// mount it by. Its size is the area's.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Blank {
    pub cut: bool,
    pub tool: Option<ToolRef>,
    pub step: f64,
    /// How far the cuts go into what is underneath.
    pub breakthrough: f64,
    /// Between the centres of the mounting holes; 0 to work it out.
    pub apart_x: f64,
    pub apart_y: f64,
    pub hole: f64,
    /// Recess for the screw head, so it sits below the surface.
    pub head: f64,
    /// How deep the recess goes; half the board's thickness until set.
    pub head_depth: Option<f64>,
    pub tabs: u32,
    pub tab_width: f64,
    pub tab_height: f64,
}

impl Default for Blank {
    fn default() -> Self {
        Blank {
            cut: false,
            tool: None,
            step: 1.0,
            breakthrough: 0.3,
            apart_x: 0.0,
            apart_y: 0.0,
            // M6 socket head screws.
            hole: 6.5,
            head: 12.0,
            head_depth: None,
            tabs: 4,
            tab_width: 5.0,
            tab_height: 2.0,
        }
    }
}

/// Least material between a screw head's recess and the edge of the board.
const WALL: f64 = 3.0;
/// The Genmitsu 3018's bed has T-slots running left to right, this far apart
/// front to back, the outer two half as far from the bed's edges. So holes a
/// whole number of them apart, centred on a board centred on the bed, are over
/// slots. Along a slot the nuts slide, so X is free.
const SLOT: f64 = 45.0;
/// How near the edge a hole is put when its place is worked out.
const INSET: f64 = 15.0;

impl Blank {
    /// How far apart the mounting holes are on a board of this size.
    pub fn apart(&self, width: f64, height: f64) -> [f64; 2] {
        let room = |size: f64| (size - 2.0 * INSET).max(0.0);
        let pick = |set: f64, auto: f64| if set > 0.0 { set } else { auto };
        [pick(self.apart_x, room(width)), pick(self.apart_y, (room(height) / SLOT).floor() * SLOT)]
    }

    /// The four mounting holes, centred on the board, in the order to cut them.
    pub fn holes(&self, width: f64, height: f64) -> Vec<Pt> {
        let [x, y] = self.apart(width, height);
        let (left, front) = ((width - x) / 2.0, (height - y) / 2.0);
        vec![[left, front], [left + x, front], [left + x, front + y], [left, front + y]]
    }

    pub fn recess(&self, thickness: f64) -> f64 {
        self.head_depth.unwrap_or(thickness / 2.0)
    }

    fn validate(&self) -> Result<(), String> {
        let check = |name: &str, v: f64, lo: f64, hi: f64| {
            (lo..=hi).contains(&v).then_some(()).ok_or(format!("{name} must be between {lo} and {hi}"))
        };
        check("new board depth per pass", self.step, 0.1, 20.0)?;
        check("depth into what is underneath", self.breakthrough, 0.0, 3.0)?;
        check("mounting holes apart in X", self.apart_x, 0.0, 3000.0)?;
        check("mounting holes apart in Y", self.apart_y, 0.0, 3000.0)?;
        check("screw hole diameter", self.hole, 2.0, 14.0)?;
        check("screw head recess", self.head, 3.0, 30.0)?;
        check("recess depth", self.head_depth.unwrap_or(0.0), 0.0, 30.0)?;
        check("tab width", self.tab_width, 0.0, 30.0)?;
        check("tab height", self.tab_height, 0.0, 30.0)?;
        if self.tabs > 20 {
            return Err("at most 20 tabs".into());
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SpoilSettings {
    /// The area of spoilboard the grid is laid out on, from work zero.
    pub width: f64,
    pub height: f64,
    pub thickness: f64,
    pub plate: f64,
    /// Whether a grid of holes is wanted at all.
    pub grid: bool,
    /// Keep the grid off the four screws the board is mounted by.
    pub miss_mounting: bool,
    /// Finished hole diameter and depth.
    pub hole: f64,
    pub depth: f64,
    /// Depth per pass, or per peck.
    pub step: f64,
    /// Centre of the first hole, from work zero.
    pub first_x: f64,
    pub first_y: f64,
    pub spacing_x: f64,
    pub spacing_y: f64,
    /// 0 for as many as fit.
    pub columns: usize,
    pub rows: usize,
    pub tool: Option<ToolRef>,
    /// Flattening the spoilboard before anything else.
    pub surface_tool: Option<ToolRef>,
    pub surface_depth: f64,
    pub surface_step: f64,
    /// Between passes, % of the bit's width.
    pub stepover: f64,
    /// Where the bolts holding the board down are, from work zero.
    pub bolts: Vec<Pt>,
    /// Holes are kept out of a circle this wide round each.
    pub bolt_dia: f64,
    pub blank: Blank,
}

impl Default for SpoilSettings {
    fn default() -> Self {
        SpoilSettings {
            width: 300.0,
            height: 180.0,
            thickness: 12.0,
            plate: 0.0,
            grid: false,
            miss_mounting: true,
            hole: 3.175,
            depth: 6.0,
            step: 1.0,
            first_x: 15.0,
            first_y: 15.0,
            spacing_x: 30.0,
            spacing_y: 30.0,
            columns: 0,
            rows: 0,
            tool: None,
            surface_tool: None,
            surface_depth: 0.5,
            surface_step: 0.5,
            stepover: 40.0,
            bolts: Vec::new(),
            bolt_dia: 12.0,
            blank: Blank::default(),
        }
    }
}

impl SpoilSettings {
    pub fn validate(&self) -> Result<(), String> {
        let check = |name: &str, v: f64, lo: f64, hi: f64| {
            (lo..=hi).contains(&v).then_some(()).ok_or(format!("{name} must be between {lo} and {hi}"))
        };
        check("width", self.width, 10.0, 3000.0)?;
        check("height", self.height, 10.0, 3000.0)?;
        check("spoilboard thickness", self.thickness, 1.0, 100.0)?;
        check("touch plate thickness", self.plate, 0.0, 30.0)?;
        check("hole diameter", self.hole, 0.2, 60.0)?;
        check("hole depth", self.depth, 0.1, 100.0)?;
        check("depth per pass", self.step, 0.1, 20.0)?;
        check("first hole X", self.first_x, 0.0, 3000.0)?;
        check("first hole Y", self.first_y, 0.0, 3000.0)?;
        check("spacing X", self.spacing_x, 1.0, 1000.0)?;
        check("spacing Y", self.spacing_y, 1.0, 1000.0)?;
        check("depth to skim off", self.surface_depth, 0.05, 10.0)?;
        check("surfacing depth per pass", self.surface_step, 0.05, 3.0)?;
        check("surfacing stepover", self.stepover, 10.0, 80.0)?;
        check("room kept round a bolt", self.bolt_dia, 1.0, 60.0)?;
        if self.bolts.len() > MAX_BOLTS {
            return Err(format!("at most {MAX_BOLTS} bolts"));
        }
        for &[x, y] in &self.bolts {
            check("bolt position", x, -100.0, 3000.0)?;
            check("bolt position", y, -100.0, 3000.0)?;
        }
        if self.columns > 500 || self.rows > 500 {
            return Err("at most 500 columns and 500 rows".into());
        }
        self.blank.validate()
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Job {
    pub checks: Vec<Check>,
    /// Centres of the holes.
    pub holes: Vec<Pt>,
    /// Places in the grid left out because of a bolt.
    pub skipped: Vec<Pt>,
    pub columns: usize,
    pub rows: usize,
    /// Empty when a check fails.
    pub operations: Vec<Operation>,
    pub millable: bool,
    /// Flattening the board; `None` until a bit is chosen for it.
    pub surfacing: Option<Surfacing>,
    /// Cutting a new board; `None` when working on the mounted one.
    pub blank: Option<NewBoard>,
    /// Where a new board of this size has its mounting holes.
    pub mounting: Vec<Pt>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct NewBoard {
    pub checks: Vec<Check>,
    pub millable: bool,
    /// The mounting holes, and how far apart they are.
    pub screws: Vec<Pt>,
    pub apart: [f64; 2],
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Surfacing {
    pub checks: Vec<Check>,
    pub millable: bool,
}

impl Job {
    fn check(&mut self, name: &'static str, ok: bool, detail: impl Into<String>) {
        let verdict = if ok { Verdict::Ok } else { Verdict::Fail };
        self.checks.push(Check { name, verdict, detail: detail.into() });
    }
}

/// How many holes fit from `first` at `spacing`, with centres up to `limit`.
fn fitting(first: f64, spacing: f64, limit: f64) -> usize {
    if first > limit + 1e-6 { 0 } else { ((limit - first) / spacing + 1e-6) as usize + 1 }
}

/// Cut a hole wider than the cutter clean to its floor: at each depth, spiral
/// down near the middle, then circle outwards to the wall.
fn clear_hole(at: Pt, hole: f64, tool: f64, step: f64, depth: f64) -> Vec<P3> {
    let wall = (hole - tool) / 2.0;
    // Near enough the middle that nothing is left standing there.
    let inner = wall.min(tool * 0.4);
    let mut radii = vec![inner];
    while radii[radii.len() - 1] < wall - 1e-9 {
        radii.push((radii[radii.len() - 1] + tool * 0.8).min(wall));
    }
    let n = geom::arc_segments(wall, TAU).max(24);
    let point = |r: f64, i: usize, z: f64| {
        let a = TAU * i as f64 / n as f64;
        [at[0] + r * a.cos(), at[1] + r * a.sin(), z]
    };
    let mut path = vec![point(inner, 0, 0.0)];
    let mut above = 0.0;
    for z in cam::levels(depth, step) {
        // Back to the middle, over what is already cleared.
        path.push(point(inner, 0, above));
        path.extend((1..=n).map(|i| point(inner, i, above + (z - above) * i as f64 / n as f64)));
        for &r in &radii {
            path.extend((0..=n).map(|i| point(r, i, z)));
        }
        above = z;
    }
    path
}

pub fn generate(s: &SpoilSettings, tools: &[Tool], machine: &Settings) -> Job {
    let mut job = Job { mounting: s.blank.holes(s.width, s.height), ..Job::default() };
    // Cutting a new board out of a sheet and working on the mounted one are
    // separate: only the first cuts an outline.
    if s.blank.cut {
        let (board, operation) = new_board(s, tools, machine);
        job.blank = Some(board);
        job.operations.extend(operation);
        return job;
    }
    // Surfacing is run first, and stands or falls on its own.
    if let Some(wanted) = s.surface_tool {
        let (surfacing, operation) = surface(s, wanted, tools, machine);
        job.surfacing = Some(surfacing);
        job.operations.extend(operation);
    }
    if s.grid {
        holes(&mut job, s, tools, machine);
    }
    job
}

fn find(tools: &[Tool], wanted: ToolRef) -> Option<&Tool> {
    tools.iter().find(|t| t.kind == wanted.kind && t.dia == wanted.dia && t.angle == wanted.angle)
}

/// Back and forth along X over the whole area, a level at a time. The bit's
/// centre goes to the edges of the area, so it overhangs them by its radius.
fn surface_path(width: f64, height: f64, stepover: f64, step: f64, depth: f64) -> Vec<P3> {
    let n = (height / stepover).ceil().max(1.0) as usize;
    let mut path = Vec::new();
    for (k, z) in cam::levels(depth, step).into_iter().enumerate() {
        for i in 0..=n {
            // Each level starts where the one above ended.
            let row = if k % 2 == 0 { i } else { n - i };
            let y = height * row as f64 / n as f64;
            let ends = if (k * (n + 1) + i).is_multiple_of(2) { [0.0, width] } else { [width, 0.0] };
            path.extend(ends.map(|x| [x, y, z]));
        }
    }
    path
}

fn surface(s: &SpoilSettings, wanted: ToolRef, tools: &[Tool], machine: &Settings) -> (Surfacing, Option<Operation>) {
    let mut job = Job::default();
    let fits = s.width <= machine.travel_x + 1e-6 && s.height <= machine.travel_y + 1e-6;
    job.check(
        "Area within the machine's travel",
        fits,
        format!("{} × {} mm; this machine travels {} × {} mm.", s.width, s.height, machine.travel_x, machine.travel_y),
    );
    job.check(
        "Spoilboard left underneath",
        s.surface_depth < s.thickness,
        format!("Skims {} mm off {} mm of spoilboard.", s.surface_depth, s.thickness),
    );
    if !s.bolts.is_empty() {
        job.checks.push(Check {
            name: "Bolts under the surfacing bit",
            verdict: Verdict::Warn,
            detail: format!(
                "The whole area is skimmed, over the {} marked bolt(s) too: their heads must be more than {} mm below the surface.",
                s.bolts.len(),
                s.surface_depth
            ),
        });
    }
    let z = s.surface_depth + machine.safe_z;
    job.check("Z travel", z <= machine.travel_z, format!("Needs {z:.1} mm; this machine has {} mm.", machine.travel_z));
    let tool = find(tools, wanted)
        .filter(|t| matches!(t.kind, Kind::Surface | Kind::Endmill))
        .and_then(|t| t.mill.map(|m| (t, m)));
    if tool.is_none() {
        job.check("Surfacing bit", false, "Choose a surfacing bit or an end mill from the tool list.");
    }
    let millable = job.checks.iter().all(|c| c.verdict != Verdict::Fail);
    let operation = tool.filter(|_| millable).map(|(tool, mill)| {
        let stepover = tool.dia * s.stepover / 100.0;
        let mut o = Operation {
            id: "surface".into(),
            name: format!("Surface {} × {} mm, {} mm off", s.width, s.height, s.surface_depth),
            tool: format!("{} mm {}", tool.dia, if tool.kind == Kind::Surface { "surfacing bit" } else { "end mill" }),
            tool_dia: tool.dia,
            feed: mill.feed,
            plunge: mill.plunge,
            spindle: mill.spindle,
            paths: vec![surface_path(s.width, s.height, stepover, s.surface_step, s.surface_depth)],
            drills: Vec::new(),
            drill_depth: 0.0,
            peck: 0.0,
            minutes: 0.0,
            cut_length: 0.0,
        };
        cam::estimate(&mut o, machine);
        o
    });
    (Surfacing { checks: job.checks, millable }, operation)
}

fn new_board(s: &SpoilSettings, tools: &[Tool], machine: &Settings) -> (NewBoard, Option<Operation>) {
    let b = &s.blank;
    let mut job = Job::default();
    let tool = b
        .tool
        .and_then(|w| find(tools, w))
        .filter(|t| t.kind == Kind::Endmill)
        .and_then(|t| t.mill.map(|m| (t, m)));
    let dia = tool.map_or(0.0, |(t, _)| t.dia);
    // The cutter runs outside the outline, so the board keeps its size.
    let (w, h) = (s.width + dia, s.height + dia);
    job.check(
        "Within the machine's travel",
        w <= machine.travel_x + 1e-6 && h <= machine.travel_y + 1e-6,
        if w <= machine.travel_x + 1e-6 && h <= machine.travel_y + 1e-6 {
            format!("The cutter covers {w:.1} × {h:.1} mm, from {:.1} mm outside zero.", dia / 2.0)
        } else {
            format!(
                "Cutting round it needs {w:.1} × {h:.1} mm; this machine travels {} × {} mm. Make the board no more than {:.1} × {:.1} mm.",
                machine.travel_x,
                machine.travel_y,
                machine.travel_x - dia,
                machine.travel_y - dia
            )
        },
    );
    let screws = b.holes(s.width, s.height);
    let apart = b.apart(s.width, s.height);
    let margin = b.head.max(b.hole) / 2.0 + WALL;
    // Inside the board, and far enough apart to leave each head its own seat.
    let room = apart[0] > b.head.max(b.hole)
        && apart[1] > b.head.max(b.hole)
        && screws[0][0] >= margin - 1e-6
        && screws[0][1] >= margin - 1e-6;
    job.check(
        "Mounting holes",
        room,
        if room {
            format!("4 holes, {} mm apart in X and {} mm in Y.", apart[0], apart[1])
        } else {
            format!("Holes {} × {} mm apart do not suit a {} × {} mm board.", apart[0], apart[1], s.width, s.height)
        },
    );
    let recess = b.recess(s.thickness);
    let under = s.thickness - recess;
    job.check(
        "Screw heads",
        recess == 0.0 || (b.head > b.hole && under >= 2.0 - 1e-9),
        if recess == 0.0 {
            "No recess: the heads stand on the surface, in the way of surfacing.".to_string()
        } else if b.head <= b.hole {
            "The recess must be wider than the screw hole.".into()
        } else if under < 2.0 - 1e-9 {
            format!("A {recess} mm recess leaves {under:.1} mm under the head; 2 mm is the least.")
        } else {
            format!(
                "{recess} mm deep, on {under:.1} mm of board. An M6 socket head is 6 mm tall: to surface over it, go deeper than 6 mm by more than you skim, or use a lower head."
            )
        },
    );
    let depth = s.thickness + b.breakthrough;
    let z = depth + machine.safe_z;
    job.check("Z travel", z <= machine.travel_z, format!("Needs {z:.1} mm; this machine has {} mm.", machine.travel_z));
    match tool {
        None => job.check("Cutter", false, "Choose an end mill from the tool list."),
        Some((t, mill)) => {
            job.check(
                "Cutter",
                t.dia <= b.hole + 0.05,
                if t.dia <= b.hole + 0.05 {
                    format!("{} mm end mill.", t.dia)
                } else {
                    format!("A {} mm end mill cannot make a {} mm screw hole.", t.dia, b.hole)
                },
            );
            if mill.reach <= 0.0 {
                job.checks.push(Check {
                    name: "Cutter is long enough",
                    verdict: Verdict::Warn,
                    detail: format!("Not checked: give its cutting length in the tool list. It must reach {depth} mm."),
                });
            } else {
                job.check("Cutter is long enough", mill.reach + 1e-6 >= depth, format!("Reaches {} mm; {depth} mm needed.", mill.reach));
            }
        }
    }
    let millable = job.checks.iter().all(|c| c.verdict != Verdict::Fail);
    let operation = tool.filter(|_| millable).map(|(tool, mill)| {
        let r = tool.dia / 2.0;
        // Screws first, while the board is still part of the sheet.
        let mut paths = Vec::new();
        for &at in &screws {
            if recess > 0.0 {
                paths.push(clear_hole(at, b.head, tool.dia, b.step, recess));
            }
            paths.push(clear_hole(at, b.hole.max(tool.dia), tool.dia, b.step, depth));
        }
        let outline = [[-r, -r], [s.width + r, -r], [s.width + r, s.height + r], [-r, s.height + r]];
        let tab_z = -(s.thickness - b.tab_height).max(0.0);
        let tabs = if b.tab_height > 0.0 && b.tab_width > 0.0 { b.tabs } else { 0 };
        paths.push(
            cam::levels(depth, b.step)
                .into_iter()
                .flat_map(|z| cam::with_tabs(&outline, z, tabs, b.tab_width + tool.dia, tab_z))
                .collect(),
        );
        let mut o = Operation {
            id: "blank".into(),
            name: format!("New board {} × {} mm, 4 mounting holes", s.width, s.height),
            tool: format!("{} mm end mill", tool.dia),
            tool_dia: tool.dia,
            feed: mill.feed,
            plunge: mill.plunge,
            spindle: mill.spindle,
            paths,
            drills: Vec::new(),
            drill_depth: 0.0,
            peck: 0.0,
            minutes: 0.0,
            cut_length: 0.0,
        };
        cam::estimate(&mut o, machine);
        o
    });
    (NewBoard { checks: job.checks, millable, screws, apart }, operation)
}

fn holes(job: &mut Job, s: &SpoilSettings, tools: &[Tool], machine: &Settings) {
    let tool = s.tool.and_then(|w| find(tools, w));
    let speeds = tool.and_then(|t| match t.kind {
        Kind::Endmill => t.mill.map(|c| (c.feed, c.plunge, c.spindle, c.reach)),
        Kind::Drill => t.drill.map(|d| (d.plunge, d.plunge, d.spindle, 0.0)),
        _ => None,
    });
    // The furthest the tool's centre goes from a hole's centre.
    let out = tool.map_or(0.0, |t| ((s.hole - t.dia) / 2.0).max(0.0));

    let limit = |size: f64, first: f64, travel: f64| (size - s.hole / 2.0).min(size - first).min(travel - out);
    let count = |wanted: usize, first: f64, spacing: f64, limit: f64| {
        if wanted > 0 { wanted } else { fitting(first, spacing, limit) }
    };
    job.columns = count(s.columns, s.first_x, s.spacing_x, limit(s.width, s.first_x, machine.travel_x));
    job.rows = count(s.rows, s.first_y, s.spacing_y, limit(s.height, s.first_y, machine.travel_y));
    let total = job.columns * job.rows;
    job.check(
        "Grid",
        total > 0 && total <= MAX_HOLES && s.spacing_x > s.hole && s.spacing_y > s.hole,
        if total == 0 {
            "No holes fit: move the first hole in, or enlarge the area.".to_string()
        } else if total > MAX_HOLES {
            format!("{total} holes is more than {MAX_HOLES}: space them further apart.")
        } else if s.spacing_x <= s.hole || s.spacing_y <= s.hole {
            "The holes would run into each other: space them further apart than their diameter.".into()
        } else {
            format!("{} × {} = {total} holes.", job.columns, job.rows)
        },
    );
    if total == 0 || total > MAX_HOLES {
        return;
    }
    // Every screw head to be missed, with the room to keep round it: the
    // mounting screws, and whatever else has been marked.
    let mounting = if s.miss_mounting { job.mounting.as_slice() } else { &[] };
    let room = s.bolt_dia.max(s.blank.head + 2.0);
    let bolts: Vec<(Pt, f64)> = mounting
        .iter()
        .map(|&at| (at, room))
        .chain(s.bolts.iter().map(|&at| (at, s.bolt_dia)))
        .collect();
    // Back and forth, row by row.
    for row in 0..job.rows {
        for i in 0..job.columns {
            let column = if row % 2 == 0 { i } else { job.columns - 1 - i };
            let at = [s.first_x + column as f64 * s.spacing_x, s.first_y + row as f64 * s.spacing_y];
            if bolts.iter().any(|&(bolt, dia)| geom::dist(at, bolt) < (s.hole + dia) / 2.0 - 1e-6) {
                job.skipped.push(at);
            } else {
                job.holes.push(at);
            }
        }
    }
    if job.holes.is_empty() {
        job.check("Bolts", false, "Every hole of the grid is where a bolt is.");
        return;
    }
    let total = job.holes.len();
    if !job.skipped.is_empty() {
        job.checks.push(Check {
            name: "Bolts",
            verdict: Verdict::Ok,
            detail: format!("{} hole(s) left out to clear the bolts: {total} to cut.", job.skipped.len()),
        });
    }

    let fold = |axis: usize, pick: fn(f64, f64) -> f64, from: f64| job.holes.iter().map(|h| h[axis]).fold(from, pick);
    let near = [fold(0, f64::min, f64::MAX), fold(1, f64::min, f64::MAX)];
    let far = [fold(0, f64::max, f64::MIN), fold(1, f64::max, f64::MIN)];
    let r = s.hole / 2.0;
    job.check(
        "Within the area",
        near[0] >= r - 1e-6 && near[1] >= r - 1e-6 && far[0] + r <= s.width + 1e-6 && far[1] + r <= s.height + 1e-6,
        format!("The holes reach X {:.1}, Y {:.1} mm of {} × {} mm.", far[0] + r, far[1] + r, s.width, s.height),
    );
    job.check(
        "Within the machine's travel",
        far[0] + out <= machine.travel_x + 1e-6 && far[1] + out <= machine.travel_y + 1e-6
            && near[0] >= out - 1e-6 && near[1] >= out - 1e-6,
        format!(
            "The tool moves to X {:.1}, Y {:.1} mm; this machine travels {} × {} mm.",
            far[0] + out, far[1] + out, machine.travel_x, machine.travel_y
        ),
    );
    // What is left once the planned surfacing has been done.
    let skim = if s.surface_tool.is_some() { s.surface_depth } else { 0.0 };
    let left = s.thickness - skim;
    let board = if skim > 0.0 {
        format!("{left} mm of spoilboard left after surfacing")
    } else {
        format!("{left} mm of spoilboard")
    };
    job.check(
        "Stays in the spoilboard",
        s.depth <= left + 1e-6,
        if s.depth <= left + 1e-6 {
            format!("{} mm deep in {board}.", s.depth)
        } else {
            format!("{} mm deep would cut into the machine's bed, under {board}.", s.depth)
        },
    );
    let z = s.depth + machine.safe_z;
    job.check("Z travel", z <= machine.travel_z, format!("Needs {z:.1} mm; this machine has {} mm.", machine.travel_z));

    let (Some(tool), Some((feed, plunge, spindle, reach))) = (tool, speeds) else {
        job.check("Cutter", false, "Choose an end mill or a drill from the tool list.");
        return;
    };
    let drill = tool.kind == Kind::Drill;
    let (fits, why) = if drill {
        let fits = (s.hole - tool.dia).abs() <= 0.1;
        (fits, format!("A {} mm drill makes only {} mm holes.", tool.dia, tool.dia))
    } else {
        (tool.dia <= s.hole + 0.05, format!("A {} mm end mill cannot make a {} mm hole.", tool.dia, s.hole))
    };
    job.check("Cutter", fits, if fits { "Suits the hole size.".to_string() } else { why });
    if !drill {
        if reach <= 0.0 {
            job.checks.push(Check {
                name: "Cutter is long enough",
                verdict: Verdict::Warn,
                detail: format!("Not checked: give its cutting length in the tool list. It must reach {} mm.", s.depth),
            });
        } else {
            job.check("Cutter is long enough", reach + 1e-6 >= s.depth, format!("Reaches {reach} mm; {} mm needed.", s.depth));
        }
    }
    job.millable = job.checks.iter().all(|c| c.verdict != Verdict::Fail);
    if !job.millable {
        return;
    }

    let mut o = Operation {
        id: "holes".into(),
        name: format!("{total} holes, {} mm across, {} mm deep", s.hole, s.depth),
        tool: format!("{} mm {}", tool.dia, if drill { "drill" } else { "end mill" }),
        tool_dia: tool.dia,
        feed,
        plunge,
        spindle,
        paths: Vec::new(),
        drills: Vec::new(),
        drill_depth: 0.0,
        peck: 0.0,
        minutes: 0.0,
        cut_length: 0.0,
    };
    if !drill && s.hole > tool.dia + 0.05 {
        o.paths = job.holes.iter().map(|&at| clear_hole(at, s.hole, tool.dia, s.step, s.depth)).collect();
    } else {
        o.drills = job.holes.clone();
        o.drill_depth = s.depth;
        o.peck = match tool.drill {
            Some(d) if drill => d.peck,
            _ => s.step,
        };
    }
    cam::estimate(&mut o, machine);
    job.operations.push(o);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Store;

    fn tools() -> Vec<Tool> {
        let mut store = Store::open(None);
        let mut tools = store.tools();
        tools.push(Tool { kind: Kind::Endmill, dia: 3.0, angle: 0.0, iso: None, drill: None, mill: None });
        store.set_tools(tools).unwrap();
        store.tools()
    }

    fn settings() -> SpoilSettings {
        let tool = Some(ToolRef { kind: Kind::Endmill, dia: 3.0, angle: 0.0 });
        // The mounting screws are tried on their own.
        SpoilSettings { grid: true, miss_mounting: false, tool, hole: 10.0, ..Default::default() }
    }

    #[test]
    fn fills_the_area_and_keeps_inside_it() {
        let job = generate(&settings(), &tools(), &Settings::default());
        assert!(job.millable, "{:?}", job.checks);
        // 15, 45 … 285 across 300, and 15 … 165 up 180.
        assert_eq!((job.columns, job.rows, job.holes.len()), (10, 6, 60));
        let o = &job.operations[0];
        assert_eq!(o.paths.len(), 60);
        assert!(o.paths.iter().flatten().all(|p| (-6.0 - 1e-9..=0.0).contains(&p[2])));
    }

    #[test]
    fn surfaces_the_whole_area_first() {
        let mut all = tools();
        let mut store = Store::open(None);
        all.push(Tool { kind: Kind::Surface, dia: 25.0, angle: 0.0, iso: None, drill: None, mill: None });
        store.set_tools(all).unwrap();
        let tools = store.tools();
        let mut s = SpoilSettings {
            surface_tool: Some(ToolRef { kind: Kind::Surface, dia: 25.0, angle: 0.0 }),
            surface_depth: 1.0,
            ..settings()
        };
        let job = generate(&s, &tools, &Settings::default());
        assert_eq!(job.operations.iter().map(|o| o.id.as_str()).collect::<Vec<_>>(), ["surface", "holes"]);
        let path = &job.operations[0].paths[0];
        // Rows no further apart than 40 % of the bit, the whole width each,
        // and no diagonal across the board between them or between levels.
        for w in path.windows(2) {
            let (dx, dy) = (w[1][0] - w[0][0], w[1][1] - w[0][1]);
            assert!(dx.abs() < 1e-9 || dy.abs() < 1e-9, "{w:?}");
            assert!(dy.abs() <= 10.0 + 1e-9);
        }
        assert!(path.iter().all(|p| (0.0..=300.0).contains(&p[0]) && (0.0..=180.0).contains(&p[1])));
        assert_eq!(path.last().unwrap()[2], -1.0);
        // Without the grid there is only the surfacing.
        let plain = generate(&SpoilSettings { grid: false, ..s.clone() }, &tools, &Settings::default());
        assert!(plain.operations.len() == 1 && plain.holes.is_empty() && plain.checks.is_empty());
        // Holes count on the board being that much thinner, and a surfacing
        // bit is not for making them.
        s.depth = 11.5;
        assert!(!generate(&s, &tools, &Settings::default()).millable);
        s.tool = s.surface_tool;
        let job = generate(&SpoilSettings { depth: 6.0, ..s }, &tools, &Settings::default());
        assert!(!job.millable && job.surfacing.unwrap().millable);
    }

    #[test]
    fn leaves_out_holes_where_bolts_are() {
        // One on a hole, one near enough to clip its edge, one well between.
        let s = SpoilSettings { bolts: vec![[15.0, 15.0], [55.0, 45.0], [30.0, 30.0]], ..settings() };
        let job = generate(&s, &tools(), &Settings::default());
        assert!(job.millable, "{:?}", job.checks);
        assert_eq!(job.skipped, [[15.0, 15.0], [45.0, 45.0]]);
        assert_eq!((job.holes.len(), job.operations[0].paths.len()), (58, 58));
        assert!(job.operations[0].name.starts_with("58 holes"));
    }

    #[test]
    fn the_grid_misses_the_mounting_screws_unasked() {
        // Holes 15 mm in, right where a 290 x 170 board's screws are.
        let s = SpoilSettings { width: 290.0, height: 170.0, miss_mounting: SpoilSettings::default().miss_mounting, ..settings() };
        let job = generate(&s, &tools(), &Settings::default());
        assert!(job.millable, "{:?}", job.checks);
        assert!(!job.skipped.is_empty());
        for hole in &job.holes {
            assert!(job.mounting.iter().all(|&screw| geom::dist(*hole, screw) >= (10.0 + 14.0) / 2.0 - 1e-6), "{hole:?}");
        }
    }

    #[test]
    fn cuts_a_new_board_with_four_mounting_holes() {
        let mill = ToolRef { kind: Kind::Endmill, dia: 3.0, angle: 0.0 };
        let mut s = SpoilSettings { width: 290.0, height: 170.0, ..settings() };
        s.blank = Blank { cut: true, tool: Some(mill), ..Default::default() };
        let job = generate(&s, &tools(), &Settings::default());
        let board = job.blank.as_ref().unwrap();
        assert!(board.millable, "{:?}", board.checks);
        // Near the ends along the slots, whole slots apart across them.
        assert_eq!(board.screws, [[15.0, 17.5], [275.0, 17.5], [275.0, 152.5], [15.0, 152.5]]);
        // Centred on the 180 mm bed, the board starts 5 mm in, which puts the
        // holes on the first and last slots.
        assert_eq!((board.screws[0][1] + 5.0, board.screws[3][1] + 5.0), (22.5, 157.5));
        let o = &job.operations[0];
        assert_eq!((o.id.as_str(), o.paths.len()), ("blank", 9));
        // The outline runs a cutter's radius outside, goes right through, and
        // stands tabs 2 mm high on the way.
        let outline = o.paths.last().unwrap();
        assert!(outline.iter().all(|p| (-1.5..=291.5).contains(&p[0]) && (-1.5..=171.5).contains(&p[1])));
        assert!(outline.iter().any(|p| (p[2] + 12.3).abs() < 1e-9));
        assert!(outline.iter().any(|p| (p[2] + 10.0).abs() < 1e-9));

        // Nothing else is cut with it, whatever is set up for the mounted board.
        assert_eq!(job.operations.len(), 1);
        assert!(job.surfacing.is_none() && job.holes.is_empty());
        let mounted = generate(&SpoilSettings { blank: Blank { cut: false, ..s.blank.clone() }, ..s.clone() }, &tools(), &Settings::default());
        assert!(mounted.blank.is_none() && mounted.mounting == board.screws);

        // The recess is half the thickness until a depth is given.
        assert_eq!(s.blank.recess(s.thickness), 6.0);
        assert!(o.paths[0].iter().all(|p| p[2] >= -6.0 - 1e-9) && o.paths[0].iter().any(|p| p[2] <= -6.0 + 1e-9));
        assert_eq!((s.blank.recess(18.0), Blank { head_depth: Some(7.0), ..s.blank.clone() }.recess(18.0)), (9.0, 7.0));

        // Spacings of one's own are taken as given.
        (s.blank.apart_x, s.blank.apart_y) = (250.0, 100.0);
        let board = generate(&s, &tools(), &Settings::default()).blank.unwrap();
        assert_eq!(board.screws[0], [20.0, 35.0]);

        // Nothing for holes off the board, or a board as big as the travel.
        for change in [|s: &mut SpoilSettings| s.blank.apart_x = 289.0, |s: &mut SpoilSettings| s.width = 300.0] {
            let mut bad = s.clone();
            change(&mut bad);
            let job = generate(&bad, &tools(), &Settings::default());
            assert!(!job.blank.unwrap().millable && job.operations.iter().all(|o| o.id != "blank"));
        }
    }

    #[test]
    fn clears_a_wide_hole_completely() {
        let path = clear_hole([0.0, 0.0], 20.0, 3.0, 2.0, 4.0);
        let floor: Vec<_> = path.iter().filter(|p| p[2] <= -4.0 + 1e-9).collect();
        // Every spot on the floor is under the cutter at some point, and it
        // never goes through the wall.
        for i in 0..=40 {
            for a in 0..24 {
                let (d, a) = (i as f64 / 4.0, a as f64 * TAU / 24.0);
                let spot = [d * a.cos(), d * a.sin()];
                let near = floor.iter().map(|p| geom::dist(spot, [p[0], p[1]])).fold(f64::MAX, f64::min);
                assert!(near <= 1.5 + 0.1, "left standing {d} mm from the centre");
            }
        }
        assert!(path.iter().all(|p| p[0].hypot(p[1]) + 1.5 <= 10.0 + 1e-9));
    }

    #[test]
    fn refuses_what_would_do_damage_or_cannot_be_reached() {
        let fails = |change: &dyn Fn(&mut SpoilSettings)| {
            let mut s = settings();
            change(&mut s);
            let job = generate(&s, &tools(), &Settings::default());
            assert!(!job.millable && job.operations.is_empty());
            job.checks.iter().filter(|c| c.verdict == Verdict::Fail).map(|c| c.name).collect::<Vec<_>>()
        };
        assert_eq!(fails(&|s| s.depth = 13.0), ["Stays in the spoilboard"]);
        assert_eq!(fails(&|s| s.hole = 2.0), ["Cutter"]);
        assert_eq!(fails(&|s| (s.columns, s.width) = (12, 400.0)), ["Within the machine's travel"]);
        assert_eq!(fails(&|s| s.columns = 11), ["Within the area", "Within the machine's travel"]);
        assert_eq!(fails(&|s| s.spacing_x = 8.0), ["Grid"]);
        assert_eq!(fails(&|s| s.tool = None), ["Cutter"]);
        // A hole the size of the cutter is simply plunged.
        let plunged = generate(&SpoilSettings { hole: 3.0, ..settings() }, &tools(), &Settings::default());
        assert_eq!((plunged.operations[0].drills.len(), plunged.operations[0].paths.len()), (60, 0));
    }
}
