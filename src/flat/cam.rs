//! Toolpaths for the layers of a drawing: one operation per layer.

use super::svg::{Drawing, Path, as_circle};
use super::{Cut, Edge, FlatSettings, LayerSettings, Zero, place};
use crate::cam::{self, Operation, P3};
use crate::geom::{self, Contour, Pt};
use crate::project::Settings;
use crate::store::{Kind, Tool};
use serde::Serialize;

/// Passes across one pocket beyond this are taken to be a mistake.
const MAX_RINGS: usize = 3000;
const MAX_POINTS: usize = 2_000_000;

#[derive(Debug, Clone, Default, Serialize)]
pub struct Job {
    /// In the order to run them.
    pub operations: Vec<Operation>,
    /// The layer each operation comes from.
    pub layers: Vec<usize>,
    /// Height of the material's top above work zero.
    pub top: f64,
    pub warnings: Vec<String>,
}

/// `machine` supplies what belongs to the machine: travel and safe height.
pub fn generate(drawing: &Drawing, s: &FlatSettings, tools: &[Tool], machine: &Settings) -> Job {
    let top = if s.zero == Zero::Spoilboard { s.thickness } else { 0.0 };
    let mut job = Job { warnings: drawing.warnings.clone(), top, ..Job::default() };
    let (layers, bounds) = place(drawing, s);
    if let Some(b) = bounds
        && (b.min[0] < -1e-6 || b.min[1] < -1e-6 || b.max[0] > s.width + 1e-6 || b.max[1] > s.height + 1e-6)
    {
        job.warnings.push("The drawing does not fit on the material where it is placed.".into());
    }
    // Small and shallow work first; what frees a part goes last.
    let rank = |c: Cut| match c {
        Cut::Engrave => 0,
        Cut::Drill => 1,
        Cut::Pocket => 2,
        Cut::Online => 3,
        Cut::Inside => 4,
        Cut::Outside => 5,
        Cut::Ignore => 6,
    };
    let mut wanted: Vec<usize> = (0..drawing.layers.len()).filter(|&i| s.layer(&drawing.layers[i].name).cut != Cut::Ignore).collect();
    wanted.sort_by_key(|&i| rank(s.layer(&drawing.layers[i].name).cut));
    for i in wanted {
        let name = &drawing.layers[i].name;
        let mut layer = s.layer(name);
        layer.depth = s.depth(&layer);
        match operation(i, name, &layers[i], &layer, s, tools, machine) {
            Ok((o, warnings)) => {
                job.warnings.extend(warnings.into_iter().map(|w| format!("{name}: {w}")));
                job.operations.push(o);
                job.layers.push(i);
            }
            Err(e) => job.warnings.push(format!("{name}: {e}")),
        }
    }
    job
}

/// The list entry a layer asks for, and whether it suits the cut.
fn find_tool<'a>(tools: &'a [Tool], layer: &LayerSettings) -> Result<&'a Tool, String> {
    let wanted = layer.tool.ok_or("choose a tool for this layer.")?;
    let tool = tools
        .iter()
        .find(|t| t.kind == wanted.kind && t.dia == wanted.dia && t.angle == wanted.angle)
        .ok_or("the chosen tool is no longer in the tool list.")?;
    let suits = match layer.cut {
        Cut::Drill => matches!(tool.kind, Kind::Drill | Kind::Endmill),
        Cut::Engrave | Cut::Online => matches!(tool.kind, Kind::Vbit | Kind::Endmill),
        _ => tool.kind == Kind::Endmill,
    };
    if !suits {
        return Err(match layer.cut {
            Cut::Drill => "drilling needs a drill or an end mill.",
            Cut::Engrave | Cut::Online => "this needs a V bit or an end mill.",
            _ => "this needs an end mill.",
        }
        .into());
    }
    Ok(tool)
}

fn operation(
    index: usize,
    name: &str,
    paths: &[Path],
    layer: &LayerSettings,
    s: &FlatSettings,
    tools: &[Tool],
    machine: &Settings,
) -> Result<(Operation, Vec<String>), String> {
    let tool = find_tool(tools, layer)?;
    let mut warnings = Vec::new();
    let depth = layer.depth;
    if depth > machine.travel_z {
        return Err(format!("{depth} mm is deeper than the machine can reach."));
    }
    if depth > s.thickness + 1.0 {
        warnings.push(format!("cuts {depth} mm into {} mm material. Check the spoilboard can take it.", s.thickness));
    }
    let speeds = match tool.kind {
        Kind::Vbit => tool.iso.map(|c| (c.feed, c.plunge, c.spindle)),
        Kind::Endmill | Kind::Ball | Kind::Surface => tool.mill.map(|c| (c.feed, c.plunge, c.spindle)),
        Kind::Drill => tool.drill.map(|d| (d.plunge, d.plunge, d.spindle)),
    };
    let (feed, plunge, spindle) = speeds.ok_or("the tool has no speeds set.")?;
    let (verb, fit) = (
        match layer.cut {
            Cut::Outside => "cut outside",
            Cut::Inside => "cut inside",
            Cut::Online => "cut on the line",
            Cut::Pocket => "pocket",
            Cut::Engrave => "engrave",
            Cut::Drill => "drill",
            Cut::Ignore => "ignore",
        },
        match tool.kind {
            Kind::Vbit => format!("V bit {}°, {} mm tip", tool.angle, tool.dia),
            Kind::Endmill => format!("{} mm end mill", tool.dia),
            Kind::Ball => format!("{} mm ball nose", tool.dia),
            Kind::Surface => format!("{} mm surfacing bit", tool.dia),
            Kind::Drill => format!("{} mm drill", tool.dia),
        },
    );
    let mut o = Operation {
        id: format!("cut-{index}"),
        name: format!("{name}: {verb}, {depth} mm"),
        tool: fit,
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
    let paths = &to_edge(paths, layer.edge, &mut warnings);
    match layer.cut {
        Cut::Drill => drill(&mut o, paths, layer, tool, &mut warnings),
        Cut::Engrave | Cut::Online => follow(&mut o, paths, layer),
        Cut::Pocket => pocket(&mut o, paths, layer, tool.dia, &mut warnings)?,
        Cut::Outside | Cut::Inside => profile(&mut o, paths, layer, s.thickness, tool.dia, &mut warnings),
        Cut::Ignore => {}
    }
    if o.paths.is_empty() && o.drills.is_empty() {
        warnings.push("nothing to cut.".into());
        return Err(warnings.join(" "));
    }
    if o.paths.iter().map(Vec::len).sum::<usize>() > MAX_POINTS {
        return Err("this would be too long a program; use a bigger tool or deeper passes.".into());
    }
    cam::estimate(&mut o, machine);
    Ok((o, warnings))
}

/// A sharp corner is drawn out to a point unless that would be this many
/// line widths long, as SVG does.
const MITRE_LIMIT: f64 = 4.0;

/// The points that the corners of a thick line add beyond a rounded edge, on
/// the side `d` away: outwards where positive.
fn mitres(c: &[Pt], d: f64) -> Vec<Contour> {
    let n = c.len();
    let mut out = Vec::new();
    for i in 0..n {
        let (a, v, b) = (c[(i + n - 1) % n], c[i], c[(i + 1) % n]);
        let normal = |p: Pt, q: Pt| {
            let l = geom::dist(p, q).max(1e-12);
            // To the right of travel, which is outwards going anticlockwise.
            [(q[1] - p[1]) / l, (p[0] - q[0]) / l]
        };
        let (m, k) = (normal(a, v), normal(v, b));
        let turn = m[0] * k[1] - m[1] * k[0];
        let along = 1.0 + m[0] * k[0] + m[1] * k[1];
        // Only corners with a gap between the two edges, and not the slight
        // ones along a curve.
        if turn * d <= 0.0 || along > 1.98 || (2.0 / along.max(1e-12)).sqrt() > MITRE_LIMIT {
            continue;
        }
        let at = |u: Pt, s: f64| [v[0] + u[0] * s, v[1] + u[1] * s];
        let tip = at([m[0] + k[0], m[1] + k[1]], d / along);
        out.push(geom::make_ccw(vec![v, at(m, d), tip, at(k, d)]));
    }
    out
}

/// Closed lines moved to the chosen edge of their thickness. Open lines have
/// no inside, and stay where they are.
fn to_edge(paths: &[Path], edge: Edge, warnings: &mut Vec<String>) -> Vec<Path> {
    let side = match edge {
        Edge::Inside => -0.5,
        Edge::Centre => return paths.to_vec(),
        Edge::Outside => 0.5,
    };
    let closed = |points| Path { points, closed: true, width: 0.0 };
    let mut out = Vec::new();
    let mut lost = 0;
    for p in paths {
        let d = p.width * side;
        if !p.closed || d == 0.0 {
            out.push(p.clone());
            continue;
        }
        // A circle stays exact, so that it can still be drilled.
        if let Some((c, r)) = as_circle(p) {
            match r + d > 0.01 {
                true => out.push(closed(geom::circle(c, r + d))),
                false => lost += 1,
            }
            continue;
        }
        let line = geom::make_ccw(p.points.clone());
        let shapes = geom::even_odd(std::slice::from_ref(&line));
        let mut moved = geom::offset(&shapes, d);
        let corners = mitres(&line, d);
        if !corners.is_empty() {
            moved = if d > 0.0 {
                let all: Vec<Contour> = moved.into_iter().flatten().chain(corners).collect();
                geom::union(&all)
            } else {
                geom::difference(&moved, &corners)
            };
        }
        if moved.is_empty() {
            lost += 1;
        }
        out.extend(moved.into_iter().flatten().filter(|c| c.len() >= 3).map(closed));
    }
    if lost > 0 {
        warnings.push(format!("{lost} shape(s) no wider than their line have no inside edge."));
    }
    out
}

fn closed_outlines(paths: &[Path], warnings: &mut Vec<String>) -> Vec<Contour> {
    let open = paths.iter().filter(|p| !p.closed).count();
    if open > 0 {
        warnings.push(format!("{open} open line(s) skipped: close them, or engrave them instead."));
    }
    paths.iter().filter(|p| p.closed).map(|p| p.points.clone()).collect()
}

/// A path round every level in turn, without lifting. `lap` gives one level.
fn down(depth: f64, step: f64, mut lap: impl FnMut(f64) -> Vec<P3>) -> Vec<P3> {
    cam::levels(depth, step).into_iter().flat_map(&mut lap).collect()
}

fn follow(o: &mut Operation, paths: &[Path], layer: &LayerSettings) {
    let mut lines: Vec<Vec<P3>> = paths
        .iter()
        .map(|p| {
            let mut line: Vec<P3> = p.points.iter().map(|q| [q[0], q[1], -layer.depth]).collect();
            if p.closed {
                line.push(line[0]);
            }
            line
        })
        .collect();
    cam::nearest_first(&mut lines);
    o.paths = lines
        .into_iter()
        .map(|line| {
            let closed = line.first() == line.last();
            let mut n = 0;
            down(layer.depth, layer.step, |z| {
                let mut lap: Vec<P3> = line.iter().map(|p| [p[0], p[1], z]).collect();
                // An open line is run back and forth.
                if !closed && n % 2 == 1 {
                    lap.reverse();
                }
                n += 1;
                lap
            })
        })
        .collect();
}

fn profile(o: &mut Operation, paths: &[Path], layer: &LayerSettings, thickness: f64, dia: f64, warnings: &mut Vec<String>) {
    let outlines = closed_outlines(paths, warnings);
    let shapes = geom::even_odd(&outlines);
    let r = dia / 2.0;
    let grown = geom::offset(&shapes, if layer.cut == Cut::Outside { r } else { -r });
    let mut rings: Vec<Contour> = grown.into_iter().flatten().filter(|c| c.len() >= 3).collect();
    if rings.len() < shapes.iter().map(Vec::len).sum() {
        warnings.push("some shapes or gaps are too narrow for the tool and are missed.".into());
    }
    // Holes and small parts while everything is still held.
    rings.sort_by(|a, b| geom::signed_area(a).abs().total_cmp(&geom::signed_area(b).abs()));
    // Tabs stand on the bottom of the material; they matter only when the cut
    // goes right through.
    let tab_z = -(thickness - layer.tab_height).max(0.0);
    let tabs = if layer.tab_height > 0.0 && layer.tab_width > 0.0 && layer.depth >= thickness - 1e-6 { layer.tabs } else { 0 };
    for ring in rings {
        o.paths.push(down(layer.depth, layer.step, |z| cam::with_tabs(&ring, z, tabs, layer.tab_width + dia, tab_z)));
    }
}

fn pocket(o: &mut Operation, paths: &[Path], layer: &LayerSettings, dia: f64, warnings: &mut Vec<String>) -> Result<(), String> {
    let shapes = geom::even_odd(&closed_outlines(paths, warnings));
    if shapes.is_empty() {
        return Ok(());
    }
    let mut ring = geom::offset(&shapes, -dia / 2.0);
    let mut laps: Vec<Vec<P3>> = Vec::new();
    while !ring.is_empty() {
        if laps.len() > MAX_RINGS {
            return Err("this pocket needs too many passes; use a bigger tool.".into());
        }
        for c in ring.iter().flatten().filter(|c| c.len() >= 3) {
            laps.push(c.iter().chain(c.first()).map(|p| [p[0], p[1], 0.0]).collect());
        }
        // Without thinning, vertex counts multiply from ring to ring.
        ring = geom::offset(&geom::simplify(&ring, 0.01), -dia * layer.stepover / 100.0);
    }
    if laps.is_empty() {
        warnings.push("the shapes are too small for the tool.".into());
        return Ok(());
    }
    cam::nearest_first(&mut laps);
    // Clear the whole floor at each depth before going deeper.
    for z in cam::levels(layer.depth, layer.step) {
        o.paths.extend(laps.iter().map(|lap| lap.iter().map(|p| [p[0], p[1], z]).collect()));
    }
    Ok(())
}

fn drill(o: &mut Operation, paths: &[Path], layer: &LayerSettings, tool: &Tool, warnings: &mut Vec<String>) {
    let mut others = 0;
    let mut odd_sizes: Vec<String> = Vec::new();
    let mut holes: Vec<(Pt, f64)> = Vec::new();
    for p in paths {
        match as_circle(p) {
            Some((c, r)) => holes.push((c, r * 2.0)),
            None => others += 1,
        }
    }
    if others > 0 {
        warnings.push(format!("{others} shape(s) that are not circles skipped."));
    }
    for (at, dia) in holes {
        if tool.kind == Kind::Endmill && dia > tool.dia + 0.05 {
            // Spiral a bigger hole out with the end mill.
            o.paths.push(cam::mill_hole(at, dia, tool.dia, layer.step, layer.depth));
            continue;
        }
        if (dia - tool.dia).abs() > 0.1 {
            let size = format!("{dia:.1}");
            if !odd_sizes.contains(&size) {
                odd_sizes.push(size);
            }
        }
        o.drills.push(at);
    }
    if !odd_sizes.is_empty() {
        warnings.push(format!("circles of {} mm are drilled with the {} mm tool.", odd_sizes.join(", "), tool.dia));
    }
    // Nearest next, from work zero.
    let mut left = std::mem::take(&mut o.drills);
    let mut here: Pt = [0.0, 0.0];
    while !left.is_empty() {
        let i = (0..left.len()).min_by(|&a, &b| geom::dist(here, left[a]).total_cmp(&geom::dist(here, left[b]))).unwrap_or(0);
        here = left.swap_remove(i);
        o.drills.push(here);
    }
    o.drill_depth = layer.depth;
    o.peck = match tool.kind {
        Kind::Drill => tool.drill.map_or(layer.step, |d| d.peck),
        _ => layer.step,
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flat::ToolRef;
    use crate::flat::svg::Layer;
    use crate::geom::Bounds;
    use crate::store::Store;

    fn square(x: f64, y: f64, size: f64) -> Path {
        Path { points: vec![[x, y], [x + size, y], [x + size, y + size], [x, y + size]], closed: true, width: 0.0 }
    }

    fn run(paths: Vec<Path>, cut: Cut, kind: Kind, change: impl FnOnce(&mut LayerSettings)) -> Job {
        let drawing = Drawing {
            width: 100.0,
            height: 100.0,
            layers: vec![Layer { name: "a".into(), color: None, hidden: false, paths }],
            warnings: Vec::new(),
        };
        let tools = Store::open(None).tools();
        let dia = match kind {
            Kind::Vbit => 0.1,
            Kind::Drill => 0.8,
            Kind::Endmill => 1.0,
            Kind::Ball => 3.0,
            Kind::Surface => 25.0,
        };
        let angle = if kind == Kind::Vbit { 30.0 } else { 0.0 };
        let mut layer = LayerSettings { cut, tool: Some(ToolRef { kind, dia, angle }), ..Default::default() };
        change(&mut layer);
        let mut s = FlatSettings { offset_x: 10.0, offset_y: 10.0, thickness: 3.0, ..Default::default() };
        s.layers.insert("a".into(), layer);
        generate(&drawing, &s, &tools, &Settings::default())
    }

    fn extent(o: &Operation) -> Bounds {
        Bounds::of(o.paths.iter().flatten().map(|p| [p[0], p[1]]))
    }

    fn deepest(o: &Operation) -> f64 {
        o.paths.iter().flatten().map(|p| p[2]).fold(0.0, f64::min)
    }

    #[test]
    fn profiles_run_half_a_tool_to_the_chosen_side() {
        for (cut, min, max) in [(Cut::Outside, 9.5, 30.5), (Cut::Inside, 10.5, 29.5), (Cut::Online, 10.0, 30.0)] {
            let job = run(vec![square(0.0, 0.0, 20.0)], cut, Kind::Endmill, |l| l.tabs = 0);
            let o = &job.operations[0];
            let b = extent(o);
            assert!((b.min[0] - min).abs() < 0.01 && (b.max[0] - max).abs() < 0.01, "{cut:?} {b:?}");
            assert_eq!(deepest(o), -3.0);
            // Three passes of 1 mm, none deeper than the last.
            let mut levels: Vec<i64> = o.paths[0].iter().map(|p| (p[2] * 1000.0).round() as i64).collect();
            levels.dedup();
            assert_eq!(levels, [-1000, -2000, -3000]);
        }
    }

    #[test]
    fn tabs_hold_the_part_only_when_cut_through() {
        let job = run(vec![square(0.0, 0.0, 20.0)], Cut::Outside, Kind::Endmill, |l| l.tab_height = 1.0);
        let top = |o: &Operation| o.paths[0].iter().filter(|p| (p[2] + 2.0).abs() < 1e-9).count();
        // The last pass (3 mm) rises to 2 mm over each tab.
        let at_tab = top(&job.operations[0]);
        let shallow = run(vec![square(0.0, 0.0, 20.0)], Cut::Outside, Kind::Endmill, |l| l.depth = 2.0);
        assert!(at_tab > top(&shallow.operations[0]) / 2 && at_tab >= 8, "{at_tab}");
        assert!(shallow.operations[0].paths[0].iter().all(|p| p[2] >= -2.0 - 1e-9));
    }

    #[test]
    fn right_through_follows_the_measured_thickness() {
        let job = run(vec![square(0.0, 0.0, 20.0)], Cut::Outside, Kind::Endmill, |l| l.through = true);
        // 3 mm material and 0.3 mm into the spoilboard, which is work zero.
        assert_eq!((job.top, deepest(&job.operations[0])), (3.0, -3.3));
        // A pocket has no "through".
        let job = run(vec![square(0.0, 0.0, 20.0)], Cut::Pocket, Kind::Endmill, |l| (l.through, l.depth) = (true, 1.0));
        assert_eq!(deepest(&job.operations[0]), -1.0);
    }

    #[test]
    fn a_pocket_clears_inside_and_leaves_islands() {
        let job = run(vec![square(0.0, 0.0, 30.0), square(10.0, 10.0, 10.0)], Cut::Pocket, Kind::Endmill, |l| l.depth = 2.0);
        let o = &job.operations[0];
        let b = extent(o);
        assert!(b.min[0] >= 10.5 - 0.01 && b.max[0] <= 39.5 + 0.01, "{b:?}");
        // The island spans 20..30; the tool centre stays half a millimetre off.
        for path in &o.paths {
            for w in path.windows(2) {
                for t in 0..=20 {
                    let t = t as f64 / 20.0;
                    let p = [w[0][0] + (w[1][0] - w[0][0]) * t, w[0][1] + (w[1][1] - w[0][1]) * t];
                    let inside = p[0] > 19.51 && p[0] < 30.49 && p[1] > 19.99 && p[1] < 30.01;
                    assert!(!inside, "cut into the island at {p:?}");
                }
            }
        }
        // The whole floor at 1 mm before any of it at 2 mm.
        let zs: Vec<f64> = o.paths.iter().map(|p| p[0][2]).collect();
        assert!(zs.windows(2).all(|w| w[1] <= w[0]) && zs[0] == -1.0 && *zs.last().unwrap() == -2.0);
    }

    #[test]
    fn drills_circles_and_bores_big_ones() {
        let circle = |x: f64, r: f64| Path { points: geom::circle([x, 0.0], r), closed: true, width: 0.0 };
        let paths = vec![circle(0.0, 0.4), circle(10.0, 3.0), square(20.0, 0.0, 2.0)];
        let drilled = run(paths.clone(), Cut::Drill, Kind::Drill, |_| {});
        assert_eq!((drilled.operations[0].drills.len(), drilled.operations[0].drill_depth), (2, 3.0));
        assert!(drilled.warnings.iter().any(|w| w.contains("not circles")));
        assert!(drilled.warnings.iter().any(|w| w.contains("6.0")));
        let bored = run(paths, Cut::Drill, Kind::Endmill, |_| {});
        assert_eq!((bored.operations[0].drills.len(), bored.operations[0].paths.len()), (1, 1));
    }

    #[test]
    fn a_thick_line_is_cut_to_the_chosen_edge() {
        let thick = Path { width: 4.0, ..square(0.0, 0.0, 20.0) };
        for (edge, min, max) in [(Edge::Inside, 12.0, 28.0), (Edge::Centre, 10.0, 30.0), (Edge::Outside, 8.0, 32.0)] {
            let job = run(vec![thick.clone()], Cut::Online, Kind::Endmill, |l| l.edge = edge);
            let o = &job.operations[0];
            let b = extent(o);
            assert!((b.min[0] - min).abs() < 0.01 && (b.max[0] - max).abs() < 0.01, "{edge:?} {b:?}");
            // Corners stay sharp, as the line is drawn.
            let corner = o.paths[0].iter().any(|p| (p[0] - min).abs() < 0.01 && (p[1] - min).abs() < 0.01);
            assert!(corner, "{edge:?}");
        }
        let circle = Path { points: geom::circle([0.0, 0.0], 3.0), closed: true, width: 1.0 };
        let job = run(vec![circle], Cut::Drill, Kind::Endmill, |l| l.edge = Edge::Inside);
        // A 5 mm hole bored with a 1 mm mill: its centre goes 2 mm out.
        let b = extent(&job.operations[0]);
        assert!((b.max[0] - b.min[0] - 4.0).abs() < 0.05, "{b:?}");
        let thin = Path { width: 30.0, ..square(0.0, 0.0, 20.0) };
        let job = run(vec![thin], Cut::Online, Kind::Endmill, |l| l.edge = Edge::Inside);
        assert!(job.operations.is_empty() && job.warnings[0].contains("no inside edge"));
    }

    #[test]
    fn says_why_a_layer_cannot_be_cut() {
        let open = Path { points: vec![[0.0, 0.0], [10.0, 0.0]], closed: false, width: 0.0 };
        let job = run(vec![open.clone()], Cut::Pocket, Kind::Endmill, |_| {});
        assert!(job.operations.is_empty() && job.warnings[0].contains("open line"));
        let job = run(vec![square(0.0, 0.0, 20.0)], Cut::Pocket, Kind::Vbit, |_| {});
        assert!(job.warnings[0].contains("needs an end mill"));
        let job = run(vec![open], Cut::Engrave, Kind::Vbit, |l| l.depth = 60.0);
        assert!(job.warnings[0].contains("deeper than the machine"));
    }
}
