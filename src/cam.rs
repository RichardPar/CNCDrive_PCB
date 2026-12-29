//! Toolpath generation: isolation, copper clearing, drilling, milling, cutout.
//!
//! Path Z values are relative to the board surface (negative is into the board).

use crate::excellon::Hole;
use crate::geom::{self, dist, Bounds, Contour, Pt, Shapes};
use crate::project::{Placed, Settings};
use serde::Serialize;
use std::collections::{BTreeMap, HashMap};
use std::f64::consts::TAU;

pub type P3 = [f64; 3];

#[derive(Debug, Clone, Serialize)]
pub struct Operation {
    pub id: String,
    pub name: String,
    /// Instruction for the tool to fit.
    pub tool: String,
    pub tool_dia: f64,
    pub feed: f64,
    pub plunge: f64,
    pub spindle: u32,
    /// Continuous cuts: plunge at the first point, cut through the rest.
    pub paths: Vec<Vec<P3>>,
    pub drills: Vec<Pt>,
    pub drill_depth: f64,
    pub peck: f64,
    pub minutes: f64,
    pub cut_length: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Problem {
    pub at: Pt,
    /// Width of the gap the tool cannot get through.
    pub gap: f64,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Job {
    pub operations: Vec<Operation>,
    pub problems: Vec<Problem>,
    pub warnings: Vec<String>,
    pub cut_width: f64,
    pub iso_depth: f64,
}

fn op(id: &str, name: String, tool: String, tool_dia: f64, feed: f64, plunge: f64, s: &Settings) -> Operation {
    Operation {
        id: id.into(),
        name,
        tool,
        tool_dia,
        feed,
        plunge,
        spindle: s.spindle,
        paths: Vec::new(),
        drills: Vec::new(),
        drill_depth: 0.0,
        peck: 0.0,
        minutes: 0.0,
        cut_length: 0.0,
    }
}

pub fn generate(placed: &Placed, s: &Settings) -> Job {
    let mut job = Job {
        warnings: placed.warnings.clone(),
        cut_width: s.cut_width(),
        iso_depth: s.iso_depth(),
        ..Job::default()
    };
    if !placed.copper.is_empty() {
        isolation(placed, s, &mut job);
        if s.clear_copper {
            clearing(placed, s, &mut job);
        }
    }
    pins(placed, s, &mut job);
    drilling(&placed.holes, s, &mut job);
    if s.cutout {
        cutout(placed, s, &mut job);
    }
    for o in &mut job.operations {
        order(o);
        // Only now: putting paths in order would mix the depths up.
        if o.id == "isolation" {
            o.paths.iter_mut().for_each(|p| *p = in_steps(p, s.iso_steps));
        }
        estimate(o, s);
    }
    job
}

/// Holes for locating pins: drilled first, so they come first in the list.
fn pins(placed: &Placed, s: &Settings, job: &mut Job) {
    if placed.align.is_empty() {
        return;
    }
    let mut o = op(
        "align",
        "Pin holes for flipping".into(),
        format!("{} mm drill", s.align_dia),
        s.align_dia,
        s.drill_plunge,
        s.drill_plunge,
        s,
    );
    o.spindle = s.drill_spindle;
    o.drills = placed.align.clone();
    o.drill_depth = s.board_thickness() + s.align_depth;
    o.peck = s.peck;
    job.operations.insert(0, o);
}

/// Close a contour into a path at depth `z`.
fn loop_path(c: &[Pt], z: f64) -> Vec<P3> {
    c.iter().chain(c.first()).map(|p| [p[0], p[1], z]).collect()
}

fn isolation(placed: &Placed, s: &Settings, job: &mut Job) {
    let w = s.cut_width();
    let z = -s.iso_depth();
    let mut o = op(
        "isolation",
        "Isolation milling".into(),
        format!("V bit {}°, {} mm tip (cuts {:.3} mm wide)", s.vbit_angle, s.vbit_tip, w),
        w,
        s.iso_feed,
        s.iso_plunge,
        s,
    );
    o.spindle = s.iso_spindle;
    for pass in 0..s.passes {
        let d = w / 2.0 + s.iso_clearance + pass as f64 * w * (1.0 - s.overlap / 100.0);
        for c in geom::offset(&placed.copper, d).iter().flatten() {
            if c.len() >= 3 {
                o.paths.push(loop_path(c, z));
            }
        }
    }
    let (between, narrowed) = dividers(&placed.copper, s);
    o.paths.extend(between.iter().map(|path| path.iter().map(|p| [p[0], p[1], z]).collect()));
    if narrowed > 0 {
        job.warnings.push(format!(
            "{narrowed} place(s) are too close together for the full {:.3} mm gap beside the copper; it is narrower there.",
            s.iso_clearance
        ));
    }
    job.problems = find_tight_gaps(&placed.copper, w / 2.0);
    if !job.problems.is_empty() {
        let min = job.problems.iter().map(|p| p.gap).fold(f64::MAX, f64::min);
        let half = (s.vbit_angle.to_radians() / 2.0).tan();
        let fit_depth = (min - s.vbit_tip) / (2.0 * half);
        let advice = if fit_depth >= s.copper_mm() {
            format!("Reduce the extra depth to {:.3} mm or less.", fit_depth - s.copper_mm())
        } else {
            "Use a finer V bit (smaller tip or angle).".into()
        };
        job.warnings.push(format!(
            "{} place(s) are too narrow for a {w:.3} mm cut and would stay shorted (narrowest {min:.3} mm). {advice}",
            job.problems.len()
        ));
    }
    job.operations.push(o);
}

/// Cuts for the places where two tracks are too close to give each its own gap.
///
/// The outlines drawn that far out merge there and vanish, which would leave the
/// tracks joined. Each such place gets a cut down the middle of the space, so
/// only there is the gap smaller. Returns the cuts and the number of places.
fn dividers(copper: &Shapes, s: &Settings) -> (Vec<Vec<Pt>>, usize) {
    let w = s.cut_width();
    let reach = w / 2.0 + s.iso_clearance;
    let mut paths = Vec::new();
    if s.iso_clearance <= 0.0 {
        return (paths, 0);
    }
    let edges = EdgeGrid::new(copper, 2.0 * reach);
    // The narrowest space between each pair of islands that are close.
    let mut gaps: BTreeMap<(usize, usize), f64> = BTreeMap::new();
    for (i, shape) in copper.iter().enumerate() {
        for &p in shape.iter().flatten() {
            for &(j, a, b) in edges.near(p) {
                if i != j {
                    let d = to_segment(p, a, b);
                    if d < 2.0 * reach {
                        let gap = gaps.entry((i.min(j), i.max(j))).or_insert(d);
                        *gap = gap.min(d);
                    }
                }
            }
        }
    }
    let size = |i: usize| copper[i].iter().map(Vec::len).sum::<usize>();
    // Narrower than the cut is a short, reported as a problem instead.
    gaps.retain(|_, gap| *gap >= w);
    for (&(a, b), &gap) in &gaps {
        // Outline whichever is simpler, and keep what passes by the other.
        let (i, j) = if size(a) <= size(b) { (a, b) } else { (b, a) };
        let wanted = |p: Pt| {
            let mut beside = false;
            for &(k, a, b) in edges.near(p) {
                let d = to_segment(p, a, b);
                // Never closer to any copper than the groove allows.
                if d < w / 2.0 - 2.0 * geom::CHORD_TOL {
                    return false;
                }
                beside |= k == j && d < reach;
            }
            beside
        };
        for c in geom::offset(&vec![copper[i].clone()], gap / 2.0).iter().flatten() {
            paths.extend(runs_where(c, wanted));
        }
    }
    (paths, gaps.len())
}

/// An island number and one straight piece of its outline.
type Edge = (usize, Pt, Pt);

/// The edges of some copper, filed by place so that only nearby ones are searched.
struct EdgeGrid {
    cell: f64,
    cells: HashMap<(i64, i64), Vec<Edge>>,
}

impl EdgeGrid {
    /// `slack` is how far from an edge it must still be found.
    fn new(copper: &Shapes, slack: f64) -> Self {
        let cell = slack.max(0.5);
        let mut cells: HashMap<(i64, i64), Vec<Edge>> = HashMap::new();
        for (i, shape) in copper.iter().enumerate() {
            for c in shape {
                for k in 0..c.len() {
                    let (a, b) = (c[k], c[(k + 1) % c.len()]);
                    // Long edges go in piece by piece, to avoid filling their whole box.
                    let pieces = (dist(a, b) / cell).ceil().max(1.0) as usize;
                    let at = |n: usize| {
                        let t = n as f64 / pieces as f64;
                        [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
                    };
                    for n in 0..pieces {
                        let (p, q) = (at(n), at(n + 1));
                        let index = |v: f64| (v / cell).floor() as i64;
                        for x in index(p[0].min(q[0]) - slack)..=index(p[0].max(q[0]) + slack) {
                            for y in index(p[1].min(q[1]) - slack)..=index(p[1].max(q[1]) + slack) {
                                cells.entry((x, y)).or_default().push((i, p, q));
                            }
                        }
                    }
                }
            }
        }
        EdgeGrid { cell, cells }
    }

    fn near(&self, p: Pt) -> &[Edge] {
        let key = ((p[0] / self.cell).floor() as i64, (p[1] / self.cell).floor() as i64);
        self.cells.get(&key).map_or(&[], Vec::as_slice)
    }
}

fn to_segment(p: Pt, a: Pt, b: Pt) -> f64 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let t = (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / (dx * dx + dy * dy).max(1e-12)).clamp(0.0, 1.0);
    dist(p, [a[0] + t * dx, a[1] + t * dy])
}

/// The stretches of a closed contour whose points are `wanted`.
fn runs_where(c: &[Pt], wanted: impl Fn(Pt) -> bool) -> Vec<Vec<Pt>> {
    let mut runs: Vec<Vec<Pt>> = vec![Vec::new()];
    for i in 0..c.len() {
        let (a, b) = (c[i], c[(i + 1) % c.len()]);
        // Long edges are walked in small steps, to find where the run ends.
        let steps = (dist(a, b) / 0.05).ceil().max(1.0) as usize;
        for k in 0..steps {
            let t = k as f64 / steps as f64;
            let p = [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
            if wanted(p) {
                runs.last_mut().unwrap().push(p);
            } else if !runs.last().unwrap().is_empty() {
                runs.push(Vec::new());
            }
        }
    }
    runs.retain(|r| r.len() >= 2);
    runs
}

/// Find places where two separate copper islands are closer than `2 * r`.
fn find_tight_gaps(copper: &Shapes, r: f64) -> Vec<Problem> {
    let boxes: Vec<Bounds> =
        copper.iter().map(|s| Bounds::of(s.iter().flatten().copied())).collect();
    let grow = |i: usize, d: f64| geom::offset(&vec![copper[i].clone()], d);
    let mut grown: Vec<Option<Shapes>> = vec![None; copper.len()];
    let mut order: Vec<usize> = (0..copper.len()).collect();
    order.sort_by(|&a, &b| boxes[a].min[0].total_cmp(&boxes[b].min[0]));
    let mut out = Vec::new();
    // Ignore differences at the level of the arc approximation.
    let r_test = (r - geom::CHORD_TOL).max(r * 0.9);
    for (k, &i) in order.iter().enumerate() {
        for &j in &order[k + 1..] {
            if boxes[j].min[0] > boxes[i].max[0] + 2.0 * r {
                break;
            }
            if !boxes[i].overlaps(&boxes[j], 2.0 * r) {
                continue;
            }
            for n in [i, j] {
                if grown[n].is_none() {
                    grown[n] = Some(grow(n, r_test));
                }
            }
            let overlap = geom::intersection(grown[i].as_ref().unwrap(), grown[j].as_ref().unwrap());
            if overlap.is_empty() {
                continue;
            }
            // With a hopelessly wide bit there are thousands of these: stop measuring.
            if out.len() >= 200 {
                for shape in overlap {
                    let b = Bounds::of(shape.into_iter().flatten());
                    let at = [(b.min[0] + b.max[0]) / 2.0, (b.min[1] + b.max[1]) / 2.0];
                    out.push(Problem { at, gap: 2.0 * r });
                }
                continue;
            }
            // Bisect for the offset at which the two islands first touch.
            let (mut lo, mut hi) = (0.0, r_test);
            let mut touch = overlap;
            for _ in 0..7 {
                let mid = (lo + hi) / 2.0;
                let x = geom::intersection(&grow(i, mid), &grow(j, mid));
                if x.is_empty() {
                    lo = mid;
                } else {
                    hi = mid;
                    touch = x;
                }
            }
            for shape in touch {
                let b = Bounds::of(shape.into_iter().flatten());
                out.push(Problem {
                    at: [(b.min[0] + b.max[0]) / 2.0, (b.min[1] + b.max[1]) / 2.0],
                    gap: lo + hi,
                });
            }
        }
    }
    out
}

/// Remove the unused copper between the isolation grooves with an end mill.
fn clearing(placed: &Placed, s: &Settings, job: &mut Job) {
    let Some(b) = placed.bounds else { return };
    let r = s.clear_tool / 2.0;
    // Keep the tool clear of the copper, overlapping the isolation groove.
    let keep = geom::offset(&placed.copper, (s.cut_width() * 0.6).max(0.05) + s.iso_clearance);
    let keep: Vec<Contour> = keep.into_iter().flatten().collect();
    let free = geom::difference(&board_area(placed, b), &keep);
    let mut o = op(
        "clearing",
        "Copper clearing".into(),
        format!("{} mm end mill", s.clear_tool),
        s.clear_tool,
        s.clear_feed,
        s.mill_plunge,
        s,
    );
    let z = -s.clear_depth();
    let mut ring = geom::offset(&geom::simplify(&free, 0.005), -r);
    for _ in 0..2000 {
        if ring.is_empty() {
            break;
        }
        for c in ring.iter().flatten() {
            if c.len() >= 3 {
                o.paths.push(loop_path(c, z));
            }
        }
        // Without thinning, vertex counts multiply from ring to ring.
        ring = geom::offset(&geom::simplify(&ring, 0.01), -s.clear_tool * 0.45);
    }
    if !o.paths.is_empty() {
        job.operations.push(o);
    }
}

/// Cut a path in `steps` equal depths without lifting, going down at the end of
/// each. An open path is run back the other way, so the bit never drags across.
fn in_steps(path: &[P3], steps: u32) -> Vec<P3> {
    let Some(&[.., depth]) = path.first() else { return Vec::new() };
    let closed = path.first() == path.last();
    levels(-depth, -depth / steps.max(1) as f64 * (1.0 + 1e-9))
        .into_iter()
        .enumerate()
        .flat_map(|(n, z)| {
            let mut round: Vec<P3> = path.iter().map(|p| [p[0], p[1], z]).collect();
            if !closed && n % 2 == 1 {
                round.reverse();
            }
            round
        })
        .collect()
}

/// Cut again, `extra` mm deeper, the parts of the isolation grooves inside
/// `area` (opposite corners). `None` if no groove crosses it.
pub fn remill(isolation: &Operation, s: &Settings, area: [f64; 4], extra: f64) -> Option<Operation> {
    let [x0, y0, x1, y1] = area;
    let (lo, hi) = ([x0.min(x1), y0.min(y1)], [x0.max(x1), y0.max(y1)]);
    let depth = s.iso_depth();
    let z = -(depth + extra);
    let mut paths: Vec<Vec<P3>> = Vec::new();
    for path in &isolation.paths {
        for w in path.windows(2) {
            // Each groove once: only the laps at full depth.
            if (w[0][2] + depth).abs() > 1e-9 || (w[1][2] + depth).abs() > 1e-9 {
                continue;
            }
            let Some((a, b)) = clip([w[0][0], w[0][1]], [w[1][0], w[1][1]], lo, hi) else { continue };
            let (a, b) = ([a[0], a[1], z], [b[0], b[1], z]);
            match paths.last_mut() {
                Some(p) if p.last() == Some(&a) => p.push(b),
                _ => paths.push(vec![a, b]),
            }
        }
    }
    if paths.is_empty() {
        return None;
    }
    let mut o = Operation {
        id: "remill".into(),
        name: format!("Re-mill area, {extra} mm deeper"),
        paths,
        drills: Vec::new(),
        ..isolation.clone()
    };
    estimate(&mut o, s);
    Some(o)
}

/// The part of the segment `a`–`b` inside the rectangle `lo`–`hi`.
fn clip(a: Pt, b: Pt, lo: Pt, hi: Pt) -> Option<(Pt, Pt)> {
    let (mut from, mut to) = (0.0_f64, 1.0_f64);
    for i in 0..2 {
        let d = b[i] - a[i];
        if d.abs() < 1e-12 {
            if a[i] < lo[i] || a[i] > hi[i] {
                return None;
            }
            continue;
        }
        let (p, q) = ((lo[i] - a[i]) / d, (hi[i] - a[i]) / d);
        from = from.max(p.min(q));
        to = to.min(p.max(q));
    }
    if to - from <= 1e-9 {
        return None;
    }
    // Keep the ends exact, so that neighbouring pieces still join.
    let at = |t: f64| match t {
        0.0 => a,
        1.0 => b,
        _ => [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t],
    };
    Some((at(from), at(to)))
}

/// Depths of successive passes down to `total`.
pub(crate) fn levels(total: f64, step: f64) -> Vec<f64> {
    let n = (total / step).ceil().max(1.0) as usize;
    (1..=n).map(|i| -total * i as f64 / n as f64).collect()
}

fn pick_bit(dia: f64, bits: &[f64]) -> f64 {
    bits.iter().copied().min_by(|a, b| (a - dia).abs().total_cmp(&(b - dia).abs())).unwrap_or(dia)
}

fn drilling(holes: &[Hole], s: &Settings, job: &mut Job) {
    let depth = s.board_thickness() + s.breakthrough;
    let mut groups: Vec<(f64, Vec<Pt>)> = Vec::new();
    let mut milled = op(
        "mill-holes",
        "Slots and large holes".into(),
        format!("{} mm end mill", s.mill_tool),
        s.mill_tool,
        s.mill_feed,
        s.mill_plunge,
        s,
    );
    let mut substituted: Vec<String> = Vec::new();
    for h in holes {
        if let Some(to) = h.to {
            if s.mill_tool > h.dia + 1e-6 {
                job.warnings.push(format!(
                    "A {} mm slot is narrower than the {} mm end mill and will be cut oversize.",
                    h.dia, s.mill_tool
                ));
            }
            milled.paths.push(mill_slot(h.at, to, h.dia, s, depth));
        } else if h.dia > s.mill_holes_over && h.dia > s.mill_tool {
            milled.paths.push(mill_hole(h.at, h.dia, s.mill_tool, s.mill_step, depth));
        } else {
            let bit = pick_bit(h.dia, &s.drill_bits);
            if (bit - h.dia).abs() > 0.005 {
                let msg = format!("{:.3} → {bit}", h.dia);
                if !substituted.contains(&msg) {
                    substituted.push(msg);
                }
            }
            match groups.iter_mut().find(|g| (g.0 - bit).abs() < 0.005) {
                Some(g) => g.1.push(h.at),
                None => groups.push((bit, vec![h.at])),
            }
        }
    }
    if !substituted.is_empty() {
        job.warnings.push(format!("Drill sizes substituted (mm): {}", substituted.join(", ")));
    }
    groups.sort_by(|a, b| a.0.total_cmp(&b.0));
    for (dia, pts) in groups {
        let mut o = op(
            &format!("drill-{}", (dia * 1000.0).round() as u64),
            format!("Drill {dia:.2} mm ({} holes)", pts.len()),
            format!("{dia:.2} mm drill"),
            dia,
            s.drill_plunge,
            s.drill_plunge,
            s,
        );
        o.spindle = s.drill_spindle;
        o.drills = pts;
        o.drill_depth = depth;
        o.peck = s.peck;
        job.operations.push(o);
    }
    if !milled.paths.is_empty() {
        job.operations.push(milled);
    }
}

pub(crate) fn mill_hole(at: Pt, dia: f64, tool: f64, step: f64, depth: f64) -> Vec<P3> {
    let r = (dia - tool) / 2.0;
    let n = geom::arc_segments(r, TAU).max(24);
    let point = |i: usize, z: f64| {
        let a = TAU * i as f64 / n as f64;
        [at[0] + r * a.cos(), at[1] + r * a.sin(), z]
    };
    // Helical descent followed by a flat finishing circle.
    let turns = (depth / step).ceil().max(1.0) as usize;
    let mut path: Vec<P3> = (0..=turns * n)
        .map(|i| point(i, -depth * i as f64 / (turns * n) as f64))
        .collect();
    path.extend((1..=n).map(|i| point(i, -depth)));
    path
}

fn mill_slot(a: Pt, b: Pt, width: f64, s: &Settings, depth: f64) -> Vec<P3> {
    let r = ((width - s.mill_tool) / 2.0).max(0.0);
    let mut path = Vec::new();
    for (k, z) in levels(depth, s.mill_step).into_iter().enumerate() {
        if r < 0.01 {
            let (from, to) = if k % 2 == 0 { (a, b) } else { (b, a) };
            path.push([from[0], from[1], z]);
            path.push([to[0], to[1], z]);
        } else {
            let mut pts = geom::circle(a, r);
            pts.extend(geom::circle(b, r));
            path.extend(loop_path(&geom::convex_hull(pts), z));
        }
    }
    path
}

/// Join stroked segments end to end into closed loops.
fn chain_loops(strokes: &[Vec<Pt>]) -> (Vec<Contour>, usize) {
    const EPS: f64 = 0.02;
    let mut pool: Vec<Vec<Pt>> = strokes.iter().filter(|s| s.len() > 1).cloned().collect();
    let mut loops = Vec::new();
    let mut open = 0;
    while let Some(mut chain) = pool.pop() {
        loop {
            let (start, end) = (chain[0], chain[chain.len() - 1]);
            if chain.len() > 2 && dist(start, end) < EPS {
                chain.pop();
                loops.push(chain);
                break;
            }
            let next = pool.iter().position(|c| dist(c[0], end) < EPS || dist(c[c.len() - 1], end) < EPS);
            let Some(i) = next else {
                // Try extending from the other end once before giving up.
                if pool.iter().any(|c| dist(c[0], start) < EPS || dist(c[c.len() - 1], start) < EPS) {
                    chain.reverse();
                    continue;
                }
                open += 1;
                break;
            };
            let mut seg = pool.swap_remove(i);
            if dist(seg[0], end) >= EPS {
                seg.reverse();
            }
            chain.extend(seg.into_iter().skip(1));
        }
    }
    (loops, open)
}

/// Which loops lie inside an odd number of others (internal cutouts).
fn nesting(loops: &[Contour]) -> Vec<bool> {
    (0..loops.len())
        .map(|i| {
            (0..loops.len()).filter(|&j| j != i && inside(loops[i][0], &loops[j])).count() % 2 == 1
        })
        .collect()
}

/// The area of the board: inside its outline, or else the design rectangle.
fn board_area(placed: &Placed, b: Bounds) -> Shapes {
    let (loops, _) = chain_loops(&placed.outline);
    if loops.is_empty() {
        return geom::union(&[vec![b.min, [b.max[0], b.min[1]], b.max, [b.min[0], b.max[1]]]]);
    }
    let nested = nesting(&loops);
    let wound: Vec<Contour> = loops
        .into_iter()
        .zip(nested)
        .map(|(l, hole)| {
            let mut l = geom::make_ccw(l);
            if hole {
                l.reverse();
            }
            l
        })
        .collect();
    geom::union(&wound)
}

/// Where the cutter's centre runs for each board outline loop, and the number
/// of tabs on it. Internal cutouts come first, so that the board is still held
/// while they are cut.
fn cutter_rings(loops: Vec<Contour>, s: &Settings) -> Vec<(Vec<Contour>, u32)> {
    let loops: Vec<Contour> = loops.into_iter().map(geom::make_ccw).collect();
    let nested = nesting(&loops);
    let mut idx: Vec<usize> = (0..loops.len()).collect();
    idx.sort_by_key(|&i| !nested[i]);
    idx.into_iter()
        .map(|i| {
            let r = s.mill_tool / 2.0;
            let d = if nested[i] { -r } else { r };
            let rings = geom::offset(&vec![vec![loops[i].clone()]], d).into_iter().flatten().collect();
            (rings, if nested[i] { 0 } else { s.tabs })
        })
        .collect()
}

/// The cutout as drawn on the board view.
#[derive(Debug, Clone, Default, Serialize)]
pub struct CutoutMarks {
    /// Cutter centre lines that go right through the board.
    pub cuts: Vec<Vec<Pt>>,
    /// Stretches where the cutter lifts to leave a holding tab.
    pub tabs: Vec<Vec<Pt>>,
    pub tool_dia: f64,
}

pub fn cutout_marks(placed: &Placed, s: &Settings) -> CutoutMarks {
    let mut marks = CutoutMarks { tool_dia: s.mill_tool, ..CutoutMarks::default() };
    if !s.cutout {
        return marks;
    }
    let depth = s.board_thickness() + s.breakthrough;
    for (rings, tabs) in cutter_rings(chain_loops(&placed.outline).0, s) {
        for ring in &rings {
            // The deepest lap shows what is cut and what is left.
            let lap = pcb_tabs(ring, -depth, tabs, s, depth);
            let mut current: (bool, Vec<Pt>) = (false, Vec::new());
            for w in lap.windows(2) {
                let (a, b) = ([w[0][0], w[0][1]], [w[1][0], w[1][1]]);
                if dist(a, b) < 1e-9 {
                    continue;
                }
                let is_tab = w[0][2] > -depth + 1e-9;
                if current.0 != is_tab || current.1.is_empty() {
                    let done = std::mem::replace(&mut current, (is_tab, vec![a]));
                    if !done.1.is_empty() {
                        if done.0 { &mut marks.tabs } else { &mut marks.cuts }.push(done.1);
                    }
                }
                current.1.push(b);
            }
            if !current.1.is_empty() {
                if current.0 { &mut marks.tabs } else { &mut marks.cuts }.push(current.1);
            }
        }
    }
    marks
}

fn cutout(placed: &Placed, s: &Settings, job: &mut Job) {
    let r = s.mill_tool / 2.0;
    let depth = s.board_thickness() + s.breakthrough;
    let (loops, open) = chain_loops(&placed.outline);
    if open > 0 {
        job.warnings.push(format!("The board outline has {open} open chain(s) that will not be cut."));
    }
    if loops.is_empty() {
        if !placed.outline.is_empty() {
            job.warnings.push(
                "The outline file has no closed loop, so no cutout was made. Turn on \u{201c}Ignore outline file\u{201d} to generate one."
                    .into(),
            );
        }
        return;
    }
    if placed.generated_outline {
        job.warnings.push(format!(
            "The cutout follows a generated {} with a {} mm margin.",
            s.auto_shape.label(),
            s.auto_margin
        ));
    }
    let mut o = op(
        "cutout",
        "Board cutout".into(),
        format!("{} mm end mill", s.mill_tool),
        s.mill_tool,
        s.mill_feed,
        s.mill_plunge,
        s,
    );
    for (rings, tabs) in cutter_rings(loops, s) {
        if rings.is_empty() {
            job.warnings.push("An internal cutout is too small for the end mill.".into());
        }
        for c in &rings {
            let mut path = Vec::new();
            for z in levels(depth, s.mill_step) {
                path.extend(pcb_tabs(c, z, tabs, s, depth));
            }
            let extent = Bounds::of(c.iter().copied());
            if extent.min[0] - r < -0.01
                || extent.min[1] - r < -0.01
                || extent.max[0] + r > s.pcb_width + 0.01
                || extent.max[1] + r > s.pcb_height + 0.01
            {
                job.warnings.push("The cutout runs off the edge of the PCB; increase the margin.".into());
            }
            o.paths.push(path);
        }
    }
    job.warnings.dedup();
    if !o.paths.is_empty() {
        job.operations.push(o);
    }
}

fn inside(p: Pt, c: &[Pt]) -> bool {
    let mut hit = false;
    for i in 0..c.len() {
        let (a, b) = (c[i], c[(i + 1) % c.len()]);
        if (a[1] > p[1]) != (b[1] > p[1]) && p[0] < a[0] + (p[1] - a[1]) / (b[1] - a[1]) * (b[0] - a[0]) {
            hit = !hit;
        }
    }
    hit
}

fn pcb_tabs(c: &[Pt], z: f64, tabs: u32, s: &Settings, depth: f64) -> Vec<P3> {
    let tab_z = -(depth - s.breakthrough - s.tab_height).max(0.0);
    let tabs = if s.tab_height > 0.0 { tabs } else { 0 };
    // Widen by the tool diameter so the remaining tab has the requested width.
    with_tabs(c, z, tabs, s.tab_width + s.mill_tool, tab_z)
}

/// One lap of a closed contour at depth `z`, lifting to `tab_z` over evenly
/// spaced stretches `span` long.
pub(crate) fn with_tabs(c: &[Pt], z: f64, tabs: u32, span: f64, tab_z: f64) -> Vec<P3> {
    let ring: Vec<Pt> = c.iter().chain(c.first()).copied().collect();
    let total: f64 = ring.windows(2).map(|w| dist(w[0], w[1])).sum();
    if tabs == 0 || z >= tab_z {
        return ring.iter().map(|p| [p[0], p[1], z]).collect();
    }
    let half = span / 2.0;
    let spans: Vec<(f64, f64)> = (0..tabs)
        .map(|i| {
            let mid = total * (i as f64 + 0.5) / tabs as f64;
            (mid - half, mid + half)
        })
        .collect();
    let in_tab = |d: f64| spans.iter().any(|&(a, b)| d > a && d < b);
    let mut out: Vec<P3> = Vec::new();
    let mut push = |p: Pt, z: f64| {
        if out.last() != Some(&[p[0], p[1], z]) {
            out.push([p[0], p[1], z]);
        }
    };
    let mut travelled = 0.0;
    for w in ring.windows(2) {
        let len = dist(w[0], w[1]);
        if len < 1e-9 {
            continue;
        }
        let mut cuts: Vec<f64> = vec![0.0, len];
        cuts.extend(
            spans.iter().flat_map(|&(a, b)| [a - travelled, b - travelled]).filter(|d| *d > 1e-9 && *d < len - 1e-9),
        );
        cuts.sort_by(f64::total_cmp);
        for k in cuts.windows(2) {
            let lerp = |d: f64| {
                let t = d / len;
                [w[0][0] + (w[1][0] - w[0][0]) * t, w[0][1] + (w[1][1] - w[0][1]) * t]
            };
            let level = if in_tab(travelled + (k[0] + k[1]) / 2.0) { tab_z } else { z };
            push(lerp(k[0]), level);
            push(lerp(k[1]), level);
        }
        travelled += len;
    }
    out
}

/// Nearest-neighbour ordering to shorten rapid moves.
fn order(o: &mut Operation) {
    let mut here: Pt = [0.0, 0.0];
    let mut drills = std::mem::take(&mut o.drills);
    while !drills.is_empty() {
        let i = (0..drills.len())
            .min_by(|&a, &b| dist(here, drills[a]).total_cmp(&dist(here, drills[b])))
            .unwrap();
        here = drills.swap_remove(i);
        o.drills.push(here);
    }
    // The cutout keeps its inside-first order, and milled holes are few.
    if o.id != "isolation" && o.id != "clearing" {
        return;
    }
    nearest_first(&mut o.paths);
}

/// Reorder paths so that each starts near where the last one ended.
pub(crate) fn nearest_first(out: &mut Vec<Vec<P3>>) {
    let mut here: Pt = [0.0, 0.0];
    let mut paths = std::mem::take(out);
    while !paths.is_empty() {
        let mut best = (0, 0, f64::MAX);
        for (i, p) in paths.iter().enumerate() {
            // A closed loop may start anywhere; an open cut only at its ends.
            let starts: Vec<usize> = if p.first() == p.last() { (0..p.len() - 1).collect() } else { vec![0, p.len() - 1] };
            for k in starts {
                let q = p[k];
                let d = (q[0] - here[0]).powi(2) + (q[1] - here[1]).powi(2);
                if d < best.2 {
                    best = (i, k, d);
                }
            }
        }
        let mut p = paths.swap_remove(best.0);
        if p.first() == p.last() {
            p.pop();
            p.rotate_left(best.1);
            p.push(p[0]);
        } else if best.1 > 0 {
            p.reverse();
        }
        // Where the tool is left: the far end of an open cut.
        here = [p[p.len() - 1][0], p[p.len() - 1][1]];
        out.push(p);
    }
}

pub(crate) fn estimate(o: &mut Operation, s: &Settings) {
    const RAPID: f64 = 1000.0;
    let mut minutes = 0.0;
    let mut cut = 0.0;
    let mut here = [0.0, 0.0];
    for p in &o.paths {
        let Some(first) = p.first() else { continue };
        minutes += dist(here, [first[0], first[1]]) / RAPID;
        minutes += (s.safe_z - first[2]) / o.plunge + s.safe_z / RAPID;
        for w in p.windows(2) {
            let xy = dist([w[0][0], w[0][1]], [w[1][0], w[1][1]]);
            if xy < 1e-9 {
                minutes += (w[1][2] - w[0][2]).abs() / o.plunge;
            } else {
                let drop = (w[0][2] - w[1][2]).max(0.0);
                minutes += (xy / o.feed).max(drop / o.plunge);
                cut += xy;
            }
        }
        let last = p[p.len() - 1];
        here = [last[0], last[1]];
    }
    for &d in &o.drills {
        minutes += dist(here, d) / RAPID + (o.drill_depth + s.safe_z) / o.plunge * 1.3;
        here = d;
    }
    o.minutes = minutes;
    o.cut_length = cut;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square(x: f64, y: f64, s: f64) -> Contour {
        vec![[x, y], [x + s, y], [x + s, y + s], [x, y + s]]
    }

    fn placed(copper: &[Contour]) -> Placed {
        Placed {
            copper: geom::union(copper),
            bounds: Some(Bounds { min: [5.0, 5.0], max: [25.0, 25.0] }),
            ..Placed::default()
        }
    }

    #[test]
    fn isolation_offsets_by_half_cut_width() {
        // Two passes by default: a second outline further out.
        let two = Settings { cutout: false, ..Settings::default() };
        assert_eq!(generate(&placed(&[square(10.0, 10.0, 5.0)]), &two).operations[0].paths.len(), 2);
        let s = Settings { passes: 1, iso_steps: 1, ..two };
        let job = generate(&placed(&[square(10.0, 10.0, 5.0)]), &s);
        let p = &job.operations[0].paths[0];
        let min_x = p.iter().map(|p| p[0]).fold(f64::MAX, f64::min);
        // The groove's inner edge stays the set gap away from the copper.
        assert!((min_x - (10.0 - s.cut_width() / 2.0 - s.iso_clearance)).abs() < 0.01);
        assert!(p.iter().all(|p| (p[2] + s.iso_depth()).abs() < 1e-9));
        assert!(job.problems.is_empty());
    }

    #[test]
    fn the_gap_beside_copper_shrinks_rather_than_join_tracks() {
        let s = Settings { cutout: false, passes: 1, iso_steps: 1, ..Settings::default() };
        // Room for the cut and a little, but not for the gap on both sides.
        let gap = s.cut_width() + 0.04;
        let job = generate(&placed(&[square(10.0, 10.0, 5.0), square(15.0 + gap, 10.0, 5.0)]), &s);
        let paths = &job.operations[0].paths;
        let x = |p: &P3| p[0];
        // A cut runs down the middle of the space between the pads.
        let middle = 15.0 + gap / 2.0;
        assert!(paths.iter().any(|path| {
            path.iter().all(|p| (x(p) - middle).abs() < 0.02) && path.len() > 50
        }));
        // Elsewhere the full gap is kept.
        let left = paths.iter().flatten().map(x).fold(f64::MAX, f64::min);
        assert!((left - (10.0 - s.cut_width() / 2.0 - s.iso_clearance)).abs() < 0.01);
        assert!(job.problems.is_empty() && job.warnings.iter().any(|w| w.contains("too close")));
    }

    #[test]
    fn the_v_bit_goes_down_in_steps() {
        let s = Settings { cutout: false, passes: 1, iso_steps: 3, ..Settings::default() };
        let job = generate(&placed(&[square(10.0, 10.0, 5.0)]), &s);
        let path = &job.operations[0].paths[0];
        let mut depths: Vec<f64> = path.iter().map(|p| p[2]).collect();
        depths.dedup();
        assert_eq!(depths.len(), 3);
        for (n, z) in depths.iter().enumerate() {
            assert!((z + s.iso_depth() * (n + 1) as f64 / 3.0).abs() < 1e-9);
        }
        // Open paths come back the other way instead of jumping to the start.
        let open = in_steps(&[[0.0, 0.0, -0.1], [1.0, 0.0, -0.1]], 2);
        assert_eq!(open.iter().map(|p| p[0]).collect::<Vec<_>>(), [0.0, 1.0, 1.0, 0.0]);
    }

    #[test]
    fn narrow_gap_is_reported() {
        let s = Settings::default();
        let job = generate(&placed(&[square(10.0, 10.0, 5.0), square(15.08, 10.0, 5.0)]), &s);
        assert_eq!(job.problems.len(), 1);
        assert!((job.problems[0].gap - 0.08).abs() < 0.02, "{}", job.problems[0].gap);
        assert!(job.warnings.iter().any(|w| w.contains("too narrow")));
    }

    #[test]
    fn clearing_has_its_own_depth() {
        let s = Settings { clear_copper: true, clear_extra_depth: 0.1, cutout: false, ..Settings::default() };
        let pad = vec![vec![vec![[14.0, 14.0], [16.0, 14.0], [16.0, 16.0], [14.0, 16.0]]]];
        let placed = Placed { copper: pad, bounds: Some(geom::Bounds { min: [10.0, 10.0], max: [20.0, 20.0] }), ..Placed::default() };
        let job = generate(&placed, &s);
        let depths = |id| {
            let o = job.operations.iter().find(|o| o.id == id).unwrap();
            o.paths.iter().flatten().map(|q| -q[2]).fold(0.0, f64::max)
        };
        assert!((depths("clearing") - (s.copper_mm() + 0.1)).abs() < 1e-9);
        assert!((depths("isolation") - s.iso_depth()).abs() < 1e-9);
    }

    #[test]
    fn clearing_stays_inside_the_board_edge() {
        let s = Settings { clear_copper: true, cutout: false, ..Settings::default() };
        let mut p = placed(&[square(12.0, 12.0, 3.0)]);
        p.outline = vec![geom::circle([15.0, 15.0], 8.0)];
        let start = p.outline[0][0];
        p.outline[0].push(start);
        let job = generate(&p, &s);
        let clearing = job.operations.iter().find(|o| o.id == "clearing").unwrap();
        let limit = 8.0 - s.clear_tool / 2.0 + 0.02;
        assert!(clearing.paths.iter().flatten().all(|q| dist([q[0], q[1]], [15.0, 15.0]) <= limit));
    }

    #[test]
    fn remill_cuts_only_inside_the_area_and_deeper() {
        let s = Settings::default();
        let d = s.iso_depth();
        // A square groove cut in two depth steps.
        let square = [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0], [0.0, 0.0]];
        let mut path: Vec<P3> = square.iter().map(|p| [p[0], p[1], -d / 2.0]).collect();
        path.extend(square.iter().map(|p| [p[0], p[1], -d]));
        let mut iso = op("isolation", "I".into(), "V".into(), 0.1, 200.0, 60.0, &s);
        iso.paths = vec![path];
        let o = remill(&iso, &s, [12.0, 12.0, 5.0, -1.0], 0.04).unwrap();
        // The right-hand half of the bottom, the right side and half the top, once.
        let z = -(d + 0.04);
        assert_eq!(o.paths, [vec![[5.0, 0.0, z], [10.0, 0.0, z], [10.0, 10.0, z], [5.0, 10.0, z]]]);
        assert!(remill(&iso, &s, [3.0, 3.0, 7.0, 7.0], 0.04).is_none());
    }

    #[test]
    fn cutout_has_tabs_and_reaches_full_depth() {
        let s = Settings::default();
        let p = Placed {
            outline: vec![
                vec![[5.0, 5.0], [45.0, 5.0], [45.0, 35.0]],
                vec![[5.0, 35.0], [45.0, 35.0]],
                vec![[5.0, 35.0], [5.0, 5.0]],
            ],
            bounds: Some(Bounds { min: [5.0, 5.0], max: [45.0, 35.0] }),
            ..Placed::default()
        };
        let job = generate(&p, &s);
        let path = &job.operations[0].paths[0];
        let depth = s.board_thickness() + s.breakthrough;
        assert!(path.iter().any(|p| (p[2] + depth).abs() < 1e-9));
        let tab_z = -(s.board_thickness() - s.tab_height);
        assert!(path.iter().any(|p| (p[2] - tab_z).abs() < 1e-9));
        assert!(path.iter().all(|p| p[0] >= 4.49 && p[0] <= 45.51));
    }

    #[test]
    fn cutout_marks_show_tabs() {
        let s = Settings::default();
        let p = Placed {
            outline: vec![vec![[5.0, 5.0], [45.0, 5.0], [45.0, 35.0], [5.0, 35.0], [5.0, 5.0]]],
            ..Placed::default()
        };
        let m = cutout_marks(&p, &s);
        assert_eq!(m.tabs.len(), s.tabs as usize);
        for t in &m.tabs {
            let len: f64 = t.windows(2).map(|w| dist(w[0], w[1])).sum();
            // The cutter's own radius eats into each end.
            assert!((len - (s.tab_width + s.mill_tool)).abs() < 1e-6, "{len}");
        }
        assert!(cutout_marks(&p, &Settings { cutout: false, ..s }).cuts.is_empty());
    }

    #[test]
    fn drills_group_and_large_holes_are_milled() {
        let s = Settings { drill_bits: vec![0.8, 1.0], cutout: false, ..Settings::default() };
        let hole = |x: f64, dia: f64| Hole { at: [x, 10.0], dia, to: None };
        let p = Placed {
            holes: vec![hole(1.0, 0.8), hole(2.0, 0.82), hole(3.0, 1.0), hole(4.0, 5.0)],
            ..Placed::default()
        };
        let job = generate(&p, &s);
        assert_eq!(job.operations.len(), 3);
        assert_eq!(job.operations[0].drills.len(), 2);
        assert_eq!(job.operations[2].id, "mill-holes");
    }
}
