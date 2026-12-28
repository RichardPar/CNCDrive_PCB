//! A grid of holes in a spoilboard, and whether the machine can cut it.

use crate::cam::{self, Operation, P3};
use crate::flat::ToolRef;
use crate::geom::{self, Pt};
use crate::project::Settings;
use crate::solid::cam::{Check, Verdict};
use crate::store::{Kind, Tool};
use serde::{Deserialize, Serialize};
use std::f64::consts::TAU;

const MAX_HOLES: usize = 2000;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SpoilSettings {
    /// The area of spoilboard the grid is laid out on, from work zero.
    pub width: f64,
    pub height: f64,
    pub thickness: f64,
    pub plate: f64,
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
}

impl Default for SpoilSettings {
    fn default() -> Self {
        SpoilSettings {
            width: 300.0,
            height: 180.0,
            thickness: 12.0,
            plate: 0.0,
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
        if self.columns > 500 || self.rows > 500 {
            return Err("at most 500 columns and 500 rows".into());
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Job {
    pub checks: Vec<Check>,
    /// Centres of the holes.
    pub holes: Vec<Pt>,
    pub columns: usize,
    pub rows: usize,
    /// Empty when a check fails.
    pub operations: Vec<Operation>,
    pub millable: bool,
    /// Flattening the board; `None` until a bit is chosen for it.
    pub surfacing: Option<Surfacing>,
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
    let mut job = Job::default();
    // Surfacing is run first, and stands or falls on its own.
    if let Some(wanted) = s.surface_tool {
        let (surfacing, operation) = surface(s, wanted, tools, machine);
        job.surfacing = Some(surfacing);
        job.operations.extend(operation);
    }
    holes(&mut job, s, tools, machine);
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
    // Back and forth, row by row.
    for row in 0..job.rows {
        for i in 0..job.columns {
            let column = if row % 2 == 0 { i } else { job.columns - 1 - i };
            job.holes.push([s.first_x + column as f64 * s.spacing_x, s.first_y + row as f64 * s.spacing_y]);
        }
    }

    let far = [
        s.first_x + (job.columns - 1) as f64 * s.spacing_x,
        s.first_y + (job.rows - 1) as f64 * s.spacing_y,
    ];
    let r = s.hole / 2.0;
    job.check(
        "Within the area",
        s.first_x >= r - 1e-6 && s.first_y >= r - 1e-6 && far[0] + r <= s.width + 1e-6 && far[1] + r <= s.height + 1e-6,
        format!("The holes reach X {:.1}, Y {:.1} mm of {} × {} mm.", far[0] + r, far[1] + r, s.width, s.height),
    );
    job.check(
        "Within the machine's travel",
        far[0] + out <= machine.travel_x + 1e-6 && far[1] + out <= machine.travel_y + 1e-6
            && s.first_x >= out - 1e-6 && s.first_y >= out - 1e-6,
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
        SpoilSettings { tool: Some(ToolRef { kind: Kind::Endmill, dia: 3.0, angle: 0.0 }), hole: 10.0, ..Default::default() }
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
        // Holes count on the board being that much thinner, and a surfacing
        // bit is not for making them.
        s.depth = 11.5;
        assert!(!generate(&s, &tools, &Settings::default()).millable);
        s.tool = s.surface_tool;
        let job = generate(&SpoilSettings { depth: 6.0, ..s }, &tools, &Settings::default());
        assert!(!job.millable && job.surfacing.unwrap().millable);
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
