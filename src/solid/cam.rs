//! Toolpaths over a model, and whether the machine can cut it at all.
//!
//! The model is turned into a grid of heights, which is all a tool coming from
//! above can ever see. Heights are measured from the top of the block.

use super::model::{Model, Triangle, place};
use super::{Direction, SolidSettings};
use crate::cam::{self, Operation, P3};
use crate::flat::{ToolRef, Zero};
use crate::geom::{self, Contour, Pt, Shapes};
use crate::project::Settings;
use crate::store::{Kind, Tool};
use serde::Serialize;

/// Largest grid of heights worked on.
const MAX_CELLS: usize = 2_000_000;
/// Largest toolpath, in points.
const MAX_POINTS: usize = 1_500_000;
/// Material left standing above this much is worth reporting, mm.
const LEFT_OVER: f32 = 0.25;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Verdict {
    Ok,
    Warn,
    /// Cannot be milled as set up.
    Fail,
}

#[derive(Debug, Clone, Serialize)]
pub struct Check {
    pub name: &'static str,
    pub verdict: Verdict,
    pub detail: String,
}

/// Heights on a regular grid, `z[y * nx + x]`, for showing on the page.
#[derive(Debug, Clone, Serialize)]
pub struct Surface {
    pub x0: f64,
    pub y0: f64,
    pub step: f64,
    pub nx: usize,
    pub ny: usize,
    pub z: Vec<f32>,
    /// Where the bit leaves material it should have taken; empty if unknown.
    pub left: Vec<bool>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Job {
    pub checks: Vec<Check>,
    /// Empty when a check fails.
    pub operations: Vec<Operation>,
    /// Height of the block's top above work zero.
    pub top: f64,
    pub surface: Option<Surface>,
}

impl Job {
    pub fn millable(&self) -> bool {
        self.checks.iter().all(|c| c.verdict != Verdict::Fail)
    }

    fn check(&mut self, name: &'static str, verdict: Verdict, detail: impl Into<String>) {
        self.checks.push(Check { name, verdict, detail: detail.into() });
    }
}

#[derive(Debug, Clone)]
struct Field {
    x0: f64,
    y0: f64,
    r: f64,
    nx: usize,
    ny: usize,
    floor: f32,
    z: Vec<f32>,
}

impl Field {
    fn new(min: [f64; 2], max: [f64; 2], r: f64, floor: f32) -> Field {
        let nx = ((max[0] - min[0]) / r).floor() as usize + 1;
        let ny = ((max[1] - min[1]) / r).floor() as usize + 1;
        Field { x0: min[0], y0: min[1], r, nx, ny, floor, z: vec![floor; nx * ny] }
    }

    fn at(&self, x: isize, y: isize) -> f32 {
        if x < 0 || y < 0 || x >= self.nx as isize || y >= self.ny as isize {
            self.floor
        } else {
            self.z[y as usize * self.nx + x as usize]
        }
    }

    /// Height between grid points, for following a line. On a slope it is
    /// blended; at a step the higher side is kept, or the tool would clip the
    /// corner.
    fn sample(&self, x: f64, y: f64) -> f64 {
        let fx = ((x - self.x0) / self.r).clamp(0.0, (self.nx - 1) as f64);
        let fy = ((y - self.y0) / self.r).clamp(0.0, (self.ny - 1) as f64);
        let (ix, iy) = (fx as usize, fy as usize);
        let (jx, jy) = ((ix + 1).min(self.nx - 1), (iy + 1).min(self.ny - 1));
        let (tx, ty) = (fx - ix as f64, fy - iy as f64);
        let v = |x: usize, y: usize| self.z[y * self.nx + x] as f64;
        let corners = [v(ix, iy), v(jx, iy), v(ix, jy), v(jx, jy)];
        let high = corners.into_iter().fold(f64::MIN, f64::max);
        if high - corners.into_iter().fold(f64::MAX, f64::min) > 2.0 * self.r {
            return high;
        }
        (corners[0] * (1.0 - tx) + corners[1] * tx) * (1.0 - ty) + (corners[2] * (1.0 - tx) + corners[3] * tx) * ty
    }

    fn raise(&mut self, x: f64, y: f64, z: f64) {
        let ix = ((x - self.x0) / self.r).round();
        let iy = ((y - self.y0) / self.r).round();
        if ix >= 0.0 && iy >= 0.0 && (ix as usize) < self.nx && (iy as usize) < self.ny {
            let cell = &mut self.z[iy as usize * self.nx + ix as usize];
            *cell = cell.max(z as f32);
        }
    }

    /// Note the highest point of a triangle over each grid point it covers.
    fn draw(&mut self, t: &Triangle) {
        let [a, b, c] = *t;
        let area = (b[0] - a[0]) * (c[1] - a[1]) - (c[0] - a[0]) * (b[1] - a[1]);
        if area.abs() > 1e-9 {
            let span = |i: usize, origin: f64, n: usize| {
                let lo = a[i].min(b[i]).min(c[i]);
                let hi = a[i].max(b[i]).max(c[i]);
                let from = ((lo - origin) / self.r).ceil().max(0.0) as usize;
                let to = (((hi - origin) / self.r).floor().max(-1.0) as isize).min(n as isize - 1);
                (from, to)
            };
            let (x0, x1) = span(0, self.x0, self.nx);
            let (y0, y1) = span(1, self.y0, self.ny);
            for iy in y0 as isize..=y1 {
                let y = self.y0 + iy as f64 * self.r;
                for ix in x0 as isize..=x1 {
                    let x = self.x0 + ix as f64 * self.r;
                    let u = ((x - a[0]) * (c[1] - a[1]) - (c[0] - a[0]) * (y - a[1])) / area;
                    let v = ((b[0] - a[0]) * (y - a[1]) - (x - a[0]) * (b[1] - a[1])) / area;
                    if u >= -1e-9 && v >= -1e-9 && u + v <= 1.0 + 1e-9 {
                        let z = a[2] + u * (b[2] - a[2]) + v * (c[2] - a[2]);
                        let cell = &mut self.z[iy as usize * self.nx + ix as usize];
                        *cell = cell.max(z as f32);
                    }
                }
            }
        }
        // The edges too, so that walls and thin fins are not lost between
        // grid points.
        for (p, q) in [(a, b), (b, c), (c, a)] {
            let n = ((q[0] - p[0]).hypot(q[1] - p[1]) / (self.r / 2.0)).ceil().max(1.0) as usize;
            for i in 0..=n {
                let k = i as f64 / n as f64;
                self.raise(p[0] + (q[0] - p[0]) * k, p[1] + (q[1] - p[1]) * k, p[2] + (q[2] - p[2]) * k);
            }
        }
    }
}

/// The shape of a tool's end: how far above its tip the surface is at each
/// grid offset within its radius.
struct Profile {
    cells: Vec<(isize, isize, f32)>,
}

impl Profile {
    fn new(dia: f64, ball: bool, r: f64) -> Profile {
        let radius = dia / 2.0;
        let reach = (radius / r).ceil() as isize + 1;
        let mut cells = Vec::new();
        for dy in -reach..=reach {
            for dx in -reach..=reach {
                // A grid point stands for its square, so measure to the near
                // side of it: the tool is never let too low.
                let d = ((dx as f64).hypot(dy as f64) * r - r * 0.71).max(0.0);
                if d <= radius {
                    let rise = if ball { radius - (radius * radius - d * d).sqrt() } else { 0.0 };
                    cells.push((dx, dy, rise as f32));
                }
            }
        }
        Profile { cells }
    }
}

/// The lowest the tip may go at each point without cutting into the model.
fn drop_tool(model: &Field, tool: &Profile) -> Field {
    let mut out = model.clone();
    for y in 0..model.ny as isize {
        for x in 0..model.nx as isize {
            let mut tip = model.floor;
            for &(dx, dy, rise) in &tool.cells {
                tip = tip.max(model.at(x + dx, y + dy) - rise);
            }
            out.z[y as usize * model.nx + x as usize] = tip;
        }
    }
    out
}

/// The surface the tool leaves, having been as low as `tips` everywhere.
fn carved(tips: &Field, tool: &Profile) -> Vec<f32> {
    let mut left = vec![0.0f32; tips.nx * tips.ny];
    for y in 0..tips.ny as isize {
        for x in 0..tips.nx as isize {
            let mut lowest = 0.0f32;
            for &(dx, dy, rise) in &tool.cells {
                let (cx, cy) = (x + dx, y + dy);
                if cx >= 0 && cy >= 0 && cx < tips.nx as isize && cy < tips.ny as isize {
                    lowest = lowest.min(tips.z[cy as usize * tips.nx + cx as usize] + rise);
                }
            }
            left[y as usize * tips.nx + x as usize] = lowest;
        }
    }
    left
}

struct Cutter<'a> {
    tool: &'a Tool,
    feed: f64,
    plunge: f64,
    spindle: u32,
    reach: f64,
    name: String,
}

fn cutter<'a>(tools: &'a [Tool], wanted: ToolRef) -> Result<Cutter<'a>, String> {
    let tool = tools
        .iter()
        .find(|t| t.kind == wanted.kind && t.dia == wanted.dia && t.angle == wanted.angle)
        .ok_or("the chosen tool is no longer in the tool list.")?;
    if !matches!(tool.kind, Kind::Endmill | Kind::Ball) {
        return Err("3D work needs an end mill or a ball nose.".into());
    }
    let c = tool.mill.ok_or("the tool has no speeds set.")?;
    let shape = if tool.kind == Kind::Ball { "ball nose" } else { "end mill" };
    Ok(Cutter { tool, feed: c.feed, plunge: c.plunge, spindle: c.spindle, reach: c.reach, name: format!("{} mm {shape}", tool.dia) })
}

fn operation(id: &str, name: String, c: &Cutter, paths: Vec<Vec<P3>>, machine: &Settings) -> Operation {
    let mut o = Operation {
        id: id.into(),
        name,
        tool: c.name.clone(),
        tool_dia: c.tool.dia,
        feed: c.feed,
        plunge: c.plunge,
        spindle: c.spindle,
        paths,
        drills: Vec::new(),
        drill_depth: 0.0,
        peck: 0.0,
        minutes: 0.0,
        cut_length: 0.0,
    };
    cam::estimate(&mut o, machine);
    o
}

/// Drop points that a straight move passes within 0.01 mm of anyway.
fn thin(path: Vec<P3>) -> Vec<P3> {
    if path.len() < 3 {
        return path;
    }
    let mut out = vec![path[0]];
    let mut from = 0;
    for end in 2..path.len() {
        let (a, b) = (path[from], path[end]);
        let along: [f64; 3] = std::array::from_fn(|i| b[i] - a[i]);
        let length2: f64 = along.iter().map(|v| v * v).sum();
        let off = |p: P3| {
            let t = (0..3).map(|i| (p[i] - a[i]) * along[i]).sum::<f64>() / length2.max(1e-12);
            (0..3).map(|i| (p[i] - a[i] - along[i] * t.clamp(0.0, 1.0)).powi(2)).sum::<f64>().sqrt()
        };
        // Checking a long run again and again would be slow.
        if end - from > 200 || path[from + 1..end].iter().any(|&p| off(p) > 0.01) {
            from = end - 1;
            out.push(path[from]);
        }
    }
    out.push(path[path.len() - 1]);
    out
}

/// Positions from `from` to `to`, no more than `gap` apart, ends included.
fn steps(from: f64, to: f64, gap: f64) -> Vec<f64> {
    let n = ((to - from).abs() / gap).ceil().max(1.0) as usize;
    (0..=n).map(|i| from + (to - from) * i as f64 / n as f64).collect()
}

/// Clear the block in levels down to `target`, back and forth in rows. Each
/// row runs only as far as there is material to take. From one stretch to the
/// next the tool stays down, riding the model or the level, which is never more
/// than one level below what is there: a slow plunge for every gap would take
/// far longer.
fn rough(target: &Field, stepdown: f64, stepover: f64) -> Result<Vec<Vec<P3>>, String> {
    let (min, max) = ([target.x0, target.y0], [
        target.x0 + (target.nx - 1) as f64 * target.r,
        target.y0 + (target.ny - 1) as f64 * target.r,
    ]);
    let deepest = -target.z.iter().copied().fold(0.0f32, f32::min) as f64;
    let mut paths: Vec<Vec<P3>> = Vec::new();
    let mut points = 0;
    let mut above = 0.0;
    for level in cam::levels(deepest.max(1e-6), stepdown) {
        let at = |x: f64, y: f64| [x, y, target.sample(x, y).max(level).min(0.0)];
        let mut path: Vec<P3> = Vec::new();
        let mut back = false;
        for y in steps(min[1], max[1], stepover) {
            let mut row: Vec<P3> = steps(min[0], max[0], target.r).into_iter().map(|x| at(x, y)).collect();
            let cuts = |p: &P3| p[2] < above - 1e-4;
            let (Some(first), Some(last)) = (row.iter().position(cuts), row.iter().rposition(cuts)) else {
                continue;
            };
            row.truncate(last + 1);
            row.drain(..first);
            if back {
                row.reverse();
            }
            back = !back;
            // Across to where this row starts.
            if let Some(&from) = path.last() {
                let to = row[0];
                let n = ((to[0] - from[0]).hypot(to[1] - from[1]) / target.r).ceil().max(1.0) as usize;
                let across = (1..n).map(|i| {
                    let k = i as f64 / n as f64;
                    at(from[0] + (to[0] - from[0]) * k, from[1] + (to[1] - from[1]) * k)
                });
                row.splice(0..0, across);
                row.insert(0, from);
                row = thin(row);
                row.remove(0);
            } else {
                row = thin(row);
            }
            points += row.len();
            path.extend(row);
            if points > MAX_POINTS {
                return Err("roughing would be too long a program; use a bigger tool or deeper levels.".into());
            }
        }
        if !path.is_empty() {
            paths.push(path);
        }
        above = level;
    }
    Ok(paths)
}

/// Passes following the surface, joined at their ends without lifting.
fn finish(tips: &Field, stepover: f64, along_x: bool) -> Result<Vec<P3>, String> {
    let lo = [tips.x0, tips.y0];
    let hi = [tips.x0 + (tips.nx - 1) as f64 * tips.r, tips.y0 + (tips.ny - 1) as f64 * tips.r];
    let (run, across) = if along_x { (0, 1) } else { (1, 0) };
    let rows = steps(lo[across], hi[across], stepover);
    if rows.len() as f64 * (hi[run] - lo[run]) / tips.r > 20.0 * MAX_POINTS as f64 {
        return Err("finishing would be too long a program; use a wider stepover.".into());
    }
    let mut path: Vec<P3> = Vec::new();
    let at = |u: f64, v: f64| {
        let p = if along_x { [u, v] } else { [v, u] };
        [p[0], p[1], tips.sample(p[0], p[1]).min(0.0)]
    };
    let mut last: Option<(f64, f64)> = None;
    for (i, &v) in rows.iter().enumerate() {
        let mut us = steps(lo[run], hi[run], tips.r);
        if i % 2 == 1 {
            us.reverse();
        }
        let mut row: Vec<P3> = Vec::new();
        // Over to the next row, following the surface on the way.
        if let Some((u, from)) = last {
            row.extend(steps(from, v, tips.r).into_iter().map(|w| at(u, w)));
        }
        row.extend(us.iter().map(|&u| at(u, v)));
        last = us.last().map(|&u| (u, v));
        path.extend(thin(row));
        if path.len() > MAX_POINTS {
            return Err("finishing would be too long a program; use a wider stepover.".into());
        }
    }
    Ok(path)
}

/// Taken off a wall by the first of the two passes around it, mm.
const WALL_SKIM: f64 = 0.6;
/// Most triangles that outlines are worked out from.
const MAX_OUTLINED: usize = 100_000;
/// Most levels up a slope.
const MAX_LEVELS: f64 = 80.0;

/// What the model covers, seen from above, of everything higher than `z`.
fn shadow(triangles: &[Triangle], z: f64) -> Shapes {
    let mut pieces: Vec<Contour> = Vec::new();
    for t in triangles {
        let mut piece: Contour = Vec::new();
        for i in 0..3 {
            let (a, b) = (t[i], t[(i + 1) % 3]);
            if a[2] > z {
                piece.push([a[0], a[1]]);
            }
            if (a[2] > z) != (b[2] > z) {
                let k = (z - a[2]) / (b[2] - a[2]);
                piece.push([a[0] + (b[0] - a[0]) * k, a[1] + (b[1] - a[1]) * k]);
            }
        }
        // Only the faces seen from above; walls are edge on.
        if piece.len() >= 3 && geom::signed_area(&piece) > 1e-9 {
            pieces.push(piece);
        }
    }
    geom::union(&pieces)
}

/// The parts of a closed loop that stay inside the box, at height `z`.
fn within(loop_: &[Pt], min: Pt, max: Pt, z: f64) -> Vec<Vec<P3>> {
    let mut runs: Vec<Vec<P3>> = Vec::new();
    let mut open = false;
    for i in 0..loop_.len() {
        let (a, b) = (loop_[i], loop_[(i + 1) % loop_.len()]);
        let (mut from, mut to) = (0.0f64, 1.0f64);
        for axis in 0..2 {
            let d = b[axis] - a[axis];
            if d.abs() < 1e-12 {
                if a[axis] < min[axis] - 1e-6 || a[axis] > max[axis] + 1e-6 {
                    to = -1.0;
                }
                continue;
            }
            let (p, q) = ((min[axis] - a[axis]) / d, (max[axis] - a[axis]) / d);
            from = from.max(p.min(q));
            to = to.min(p.max(q));
        }
        if from > to {
            open = false;
            continue;
        }
        let at = |k: f64| [a[0] + (b[0] - a[0]) * k, a[1] + (b[1] - a[1]) * k, z];
        if !open || from > 0.0 {
            runs.push(vec![at(from)]);
        }
        runs.last_mut().unwrap().push(at(to));
        open = to >= 1.0;
    }
    runs
}

/// Passes around everything that stands above each level, starting on the
/// floor and working up. The bit comes at each wall from the cleared side:
/// once a little way off, then on the line. A level whose outline is that of
/// the one below has been cut already, so upright walls take one level.
fn around(
    triangles: &[Triangle],
    floor: f64,
    step: f64,
    radius: f64,
    min: Pt,
    max: Pt,
) -> Result<Vec<Vec<P3>>, String> {
    if triangles.len() > MAX_OUTLINED {
        return Err("the model is too detailed to follow its outlines; use passes along X or Y.".into());
    }
    let step = step.max(-floor / MAX_LEVELS);
    let mut paths: Vec<Vec<P3>> = Vec::new();
    let mut below = None;
    let mut points = 0;
    let mut level = floor;
    while level < -1e-3 {
        let shapes = shadow(triangles, level + 0.01);
        let size = (geom::total_area(&shapes), shapes.iter().flatten().map(Vec::len).sum::<usize>());
        if below.is_none_or(|(area, n): (f64, usize)| (area - size.0).abs() > 0.01 || n != size.1) {
            for extra in [WALL_SKIM, 0.0] {
                for shape in geom::offset(&shapes, radius + extra) {
                    for (i, mut c) in shape.into_iter().enumerate() {
                        // Climb milling: clockwise around the outside of what
                        // is kept, the other way inside it.
                        if (geom::signed_area(&c) > 0.0) == (i == 0) {
                            c.reverse();
                        }
                        for run in within(&c, min, max, level) {
                            points += run.len();
                            paths.push(run);
                        }
                    }
                }
            }
        }
        if points > MAX_POINTS {
            return Err("following the outlines would be too long a program; use a wider stepover.".into());
        }
        below = Some(size);
        level += step;
    }
    Ok(paths)
}

/// Area of surface facing down above the floor, which nothing from above can
/// reach behind.
fn overhang(triangles: &[Triangle], floor: f64) -> f64 {
    triangles
        .iter()
        .filter(|t| t.iter().all(|p| p[2] > floor + 0.05))
        .map(|[a, b, c]| {
            let u: [f64; 3] = std::array::from_fn(|i| b[i] - a[i]);
            let v: [f64; 3] = std::array::from_fn(|i| c[i] - a[i]);
            let n = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
            let length = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
            // Downward by more than a few degrees; `n[2]` is twice the area
            // seen from below.
            if n[2] < -0.1 * length { -n[2] / 2.0 } else { 0.0 }
        })
        .sum()
}

/// A coarser copy for drawing: the highest point in each square.
fn shown(f: &Field, left: &[bool]) -> Surface {
    let k = f.nx.max(f.ny).div_ceil(220).max(1);
    let (nx, ny) = (f.nx.div_ceil(k), f.ny.div_ceil(k));
    let mut z = vec![f.floor; nx * ny];
    let mut marked = vec![false; if left.is_empty() { 0 } else { nx * ny }];
    for y in 0..f.ny {
        for x in 0..f.nx {
            let at = (y / k) * nx + x / k;
            z[at] = z[at].max(f.z[y * f.nx + x]);
            if !left.is_empty() {
                marked[at] |= left[y * f.nx + x];
            }
        }
    }
    let step = f.r * k as f64;
    let half = f.r * (k - 1) as f64 / 2.0;
    Surface { x0: f.x0 + half, y0: f.y0 + half, step, nx, ny, z, left: marked }
}

/// Most triangles sent to the page to be drawn as they are.
const MAX_DRAWN: usize = 60_000;

/// The model in place, for showing before anything is generated: its heights,
/// its size and, unless there are too many, its triangles as x, y, z of each
/// corner in turn.
pub fn preview(model: &Model, s: &SolidSettings) -> (Surface, [f64; 3], Option<Vec<f32>>) {
    let (triangles, size) = place(model, s.scale, s.turn, [s.offset_x, s.offset_y], -s.sink);
    let floor = (-s.sink - size[2]) as f32;
    let r = (size[0].max(size[1]) / 220.0).max(0.05);
    // A little of the floor around it, so that its walls show.
    let edge = (size[0].max(size[1]) * 0.05).max(1.0);
    let min = [s.offset_x - edge, s.offset_y - edge];
    let max = [s.offset_x + size[0] + edge, s.offset_y + size[1] + edge];
    let mut field = Field::new(min, max, r, floor);
    triangles.iter().for_each(|t| field.draw(t));
    let mesh = (triangles.len() <= MAX_DRAWN)
        .then(|| triangles.iter().flatten().flatten().map(|&v| v as f32).collect());
    (shown(&field, &[]), size, mesh)
}

/// Check the model against the block and the machine and, if it can be cut,
/// make the toolpaths.
pub fn generate(model: &Model, s: &SolidSettings, tools: &[Tool], machine: &Settings) -> Job {
    let top = if s.zero == Zero::Spoilboard { s.thickness } else { 0.0 };
    let mut job = Job { top, ..Job::default() };
    let (triangles, size) = place(model, s.scale, s.turn, [s.offset_x, s.offset_y], -s.sink);
    let [w, h, tall] = size;
    let floor = -s.sink - tall;
    let depth = -floor;

    let fits = s.offset_x + w <= s.width + 1e-6 && s.offset_y + h <= s.height + 1e-6;
    job.check(
        "Fits the block",
        if fits && depth + s.base <= s.thickness + 1e-6 { Verdict::Ok } else { Verdict::Fail },
        format!(
            "Model {w:.1} × {h:.1} × {tall:.1} mm; needs a block of at least {:.1} × {:.1} × {:.1} mm where it is placed.",
            s.offset_x + w,
            s.offset_y + h,
            depth + s.base
        ),
    );

    let mut chosen = Vec::new();
    for (what, wanted) in [("Roughing tool", s.rough_tool), ("Finishing tool", s.finish_tool)] {
        match wanted.map(|t| cutter(tools, t)) {
            Some(Ok(c)) => chosen.push((what, c)),
            Some(Err(e)) => job.check(what, Verdict::Fail, e),
            None => {}
        }
    }
    let rougher = chosen.iter().find(|c| c.0 == "Roughing tool").map(|c| &c.1);
    let finisher = chosen.iter().find(|c| c.0 == "Finishing tool").map(|c| &c.1);
    if rougher.is_none() && finisher.is_none() {
        job.check("Tools", Verdict::Fail, "Choose a roughing tool, a finishing tool or both.");
    }

    // Room for the biggest bit beside the model, kept on the block.
    let widest = chosen.iter().map(|c| c.1.tool.dia).fold(0.0, f64::max);
    let margin = widest + s.allowance + 0.5;
    let min = [(s.offset_x - margin).max(0.0), (s.offset_y - margin).max(0.0)];
    let max = [(s.offset_x + w + margin).min(s.width.max(s.offset_x + w)), (s.offset_y + h + margin).min(s.height.max(s.offset_y + h))];
    let on_table = max[0] <= machine.travel_x + 1e-6 && max[1] <= machine.travel_y + 1e-6;
    job.check(
        "Within the machine's travel",
        if on_table { Verdict::Ok } else { Verdict::Fail },
        format!("The tool moves to X {:.1}, Y {:.1} mm; this machine travels {} × {} mm.", max[0], max[1], machine.travel_x, machine.travel_y),
    );
    // Down to the deepest cut, and up again over the block.
    let z_needed = depth + machine.safe_z;
    job.check(
        "Z travel",
        if z_needed <= machine.travel_z { Verdict::Ok } else { Verdict::Fail },
        format!("Needs {z_needed:.1} mm of Z from the deepest cut to safe height; this machine has {} mm.", machine.travel_z),
    );
    for (what, c) in &chosen {
        let name = if *what == "Roughing tool" { "Roughing bit is long enough" } else { "Finishing bit is long enough" };
        if c.reach <= 0.0 {
            job.check(name, Verdict::Warn, format!("Not checked: give the cutting length of the {} in the tool list. It must reach {depth:.1} mm.", c.name));
        } else if c.reach + 1e-6 < depth {
            job.check(name, Verdict::Fail, format!("The {} reaches {} mm, but the model is cut {depth:.1} mm deep.", c.name, c.reach));
        } else {
            job.check(name, Verdict::Ok, format!("Reaches {} mm; {depth:.1} mm needed.", c.reach));
        }
    }
    let hanging = overhang(&triangles, floor);
    job.check(
        "No overhangs",
        if hanging < 1.0 { Verdict::Ok } else { Verdict::Warn },
        if hanging < 1.0 {
            "Everything can be seen from above.".to_string()
        } else {
            format!("About {hanging:.0} mm² of surface faces downwards. The bit cannot get under it: it is left solid. Turning the model may help.")
        },
    );

    let finest = chosen.iter().map(|c| c.1.tool.dia).fold(f64::INFINITY, f64::min);
    let finest = if finest.is_finite() { finest } else { 3.0 };
    let area = (max[0] - min[0]) * (max[1] - min[1]);
    // Also not too fine for the widest bit, or the calculation takes for ever.
    let r = (finest / 16.0).clamp(0.05, 0.5).max(widest / 40.0).max((area / MAX_CELLS as f64).sqrt());
    if r > finest / 6.0 {
        job.check("Detail of the calculation", Verdict::Warn, format!("Heights are worked out only every {r:.2} mm: the area is large, or the two bits very different, for so small a bit."));
    }
    let mut field = Field::new(min, max, r, floor as f32);
    triangles.iter().for_each(|t| field.draw(t));

    let mut left = Vec::new();
    // What is left is judged by the last tool to pass.
    if let Some(c) = finisher.or(rougher) {
        let profile = Profile::new(c.tool.dia, c.tool.kind == Kind::Ball, r);
        let after = carved(&drop_tool(&field, &profile), &profile);
        let over: Vec<bool> = after.iter().zip(&field.z).map(|(a, m)| a - m > LEFT_OVER).collect();
        // A line one grid point wide along a wall is the grid, not the tool.
        let solid = |x: usize, y: usize| {
            x > 0 && y > 0 && x + 1 < field.nx && y + 1 < field.ny
                && (x - 1..=x + 1).all(|i| (y - 1..=y + 1).all(|j| over[j * field.nx + i]))
        };
        left = (0..over.len()).map(|i| solid(i % field.nx, i / field.nx)).collect();
        let (mut cells, mut worst) = (0usize, 0.0f32);
        for i in 0..left.len() {
            if left[i] {
                cells += 1;
                worst = worst.max(after[i] - field.z[i]);
            }
        }
        let patch = cells as f64 * r * r;
        job.check(
            "Detail the bit can reach",
            if patch < 1.0 { Verdict::Ok } else { Verdict::Warn },
            if patch < 1.0 {
                format!("The {} reaches the whole surface.", c.name)
            } else {
                format!("The {} leaves material over about {patch:.0} mm², up to {worst:.1} mm high (red on the view): narrow gaps, inside corners or too near the block's edge.", c.name)
            },
        );
    }
    job.surface = Some(shown(&field, &left));
    let outlines = s.direction == Direction::Around && finisher.is_some();
    if outlines {
        if finisher.is_some_and(|c| c.tool.kind != Kind::Endmill) {
            job.check("Passes around the shapes", Verdict::Fail, "These need an end mill to finish with; a ball nose needs passes along X or Y.");
        }
        if rougher.is_none() {
            job.check("Passes around the shapes", Verdict::Fail, "Choose a roughing tool too: it is what clears the floor.");
        }
    }
    if !job.millable() {
        return job;
    }

    let mut operations = Vec::new();
    if let Some(c) = rougher {
        let profile = Profile::new(c.tool.dia, c.tool.kind == Kind::Ball, r);
        let mut target = drop_tool(&field, &profile);
        // Outline passes only touch the walls, so roughing must finish the floor.
        let allowance = if finisher.is_some() && !outlines { s.allowance as f32 } else { 0.0 };
        target.z.iter_mut().for_each(|z| *z = (*z + allowance).min(0.0));
        match rough(&target, s.stepdown, c.tool.dia * s.rough_stepover / 100.0) {
            Ok(paths) if !paths.is_empty() => {
                // Less than the model's height where it brings its own floor.
                let deepest = -paths.iter().flatten().map(|p| p[2]).fold(0.0, f64::min);
                operations.push(operation("rough", format!("Roughing, {deepest:.1} mm deep"), c, paths, machine));
            }
            Ok(_) => job.check("Roughing", Verdict::Warn, "There is nothing to rough out."),
            Err(e) => job.check("Roughing", Verdict::Fail, e),
        }
    }
    if let Some(c) = finisher {
        let profile = Profile::new(c.tool.dia, c.tool.kind == Kind::Ball, r);
        let tips = drop_tool(&field, &profile);
        let ways: &[bool] = match s.direction {
            Direction::X => &[true],
            Direction::Y => &[false],
            Direction::Both => &[true, false],
            Direction::Around => &[],
        };
        let (name, made) = if outlines {
            // The deepest the roughing goes.
            let bottom = tips.z.iter().copied().fold(0.0f32, f32::min) as f64;
            let paths = around(&triangles, bottom, s.finish_stepover, c.tool.dia / 2.0, min, max);
            ("Walls, from the floor up", paths)
        } else {
            let rows = ways.iter().map(|&x| finish(&tips, s.finish_stepover, x)).collect();
            ("Finishing the surface", rows)
        };
        match made {
            Ok(paths) if paths.is_empty() => job.check("Finishing", Verdict::Warn, "There are no walls to go around."),
            Ok(paths) => operations.push(operation("finish", name.into(), c, paths, machine)),
            Err(e) => job.check("Finishing", Verdict::Fail, e),
        }
    }
    if job.millable() {
        job.operations = operations;
    }
    job
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::solid::model::{load, tests::box_stl};
    use crate::store::Store;

    fn tools() -> Vec<Tool> {
        let mut store = Store::open(None);
        let mut tools = store.tools();
        for (kind, dia) in [(Kind::Endmill, 3.0), (Kind::Ball, 3.0)] {
            tools.push(Tool { kind, dia, angle: 0.0, iso: None, drill: None, mill: None });
        }
        store.set_tools(tools).unwrap();
        store.tools()
    }

    fn settings() -> SolidSettings {
        SolidSettings {
            width: 60.0,
            height: 50.0,
            thickness: 10.0,
            offset_x: 10.0,
            offset_y: 10.0,
            rough_tool: Some(ToolRef { kind: Kind::Endmill, dia: 3.0, angle: 0.0 }),
            finish_tool: Some(ToolRef { kind: Kind::Ball, dia: 3.0, angle: 0.0 }),
            finish_stepover: 0.5,
            ..Default::default()
        }
    }

    /// Height of the model, a 20 × 10 × 4 box with its top at the block's top.
    fn model_height(x: f64, y: f64) -> f64 {
        if (10.0..=30.0).contains(&x) && (10.0..=20.0).contains(&y) { 0.0 } else { -4.0 }
    }

    /// How far the tool at `p` goes into the model.
    fn gouge(p: P3, radius: f64, ball: bool) -> f64 {
        let mut worst = 0.0f64;
        for i in -15..=15 {
            for j in -15..=15 {
                let (dx, dy) = (i as f64 / 10.0, j as f64 / 10.0);
                let d = dx.hypot(dy);
                if d <= radius {
                    let under = p[2] + if ball { radius - (radius * radius - d * d).sqrt() } else { 0.0 };
                    worst = worst.max(model_height(p[0] + dx, p[1] + dy) - under);
                }
            }
        }
        worst
    }

    #[test]
    fn carves_a_box_without_touching_it() {
        let model = load("a.stl", box_stl(20.0, 10.0, 4.0).as_bytes()).unwrap();
        let job = generate(&model, &settings(), &tools(), &Settings::default());
        assert!(job.millable(), "{:?}", job.checks);
        assert_eq!(job.operations.iter().map(|o| o.id.as_str()).collect::<Vec<_>>(), ["rough", "finish"]);
        for (o, ball) in job.operations.iter().zip([false, true]) {
            let mut lowest = 0.0f64;
            for path in &o.paths {
                for w in path.windows(2) {
                    for k in 0..=4 {
                        let p: P3 = std::array::from_fn(|i| w[0][i] + (w[1][i] - w[0][i]) * k as f64 / 4.0);
                        assert!(p[2] <= 1e-9 && p[2] >= -4.0 - 1e-6, "{p:?}");
                        assert!(gouge(p, 1.5, ball) < 0.02, "{} cuts into the model at {p:?}", o.id);
                        lowest = lowest.min(p[2]);
                    }
                }
            }
            // Roughing stops short by what it leaves for finishing.
            let wanted = if o.id == "rough" { -3.7 } else { -4.0 };
            assert!((lowest - wanted).abs() < 1e-3, "{} only reaches {lowest}", o.id);
        }
        // Roughing works down in levels, none more than the step below the last.
        let mut levels: Vec<i64> = job.operations[0].paths.iter().map(|p| (p.iter().map(|q| q[2]).fold(0.0, f64::min) * 100.0).round() as i64).collect();
        levels.dedup();
        // One unbroken path for each.
        assert_eq!(levels, [-123, -247, -370]);
        assert_eq!(job.operations[0].paths.len(), 3);
    }

    fn verdict(job: &Job, name: &str) -> Verdict {
        job.checks.iter().find(|c| c.name == name).unwrap_or_else(|| panic!("no check {name}: {:?}", job.checks)).verdict
    }

    #[test]
    fn says_when_it_cannot_be_milled() {
        let model = load("a.stl", box_stl(20.0, 10.0, 4.0).as_bytes()).unwrap();
        let run = |change: &dyn Fn(&mut SolidSettings, &mut Settings)| {
            let (mut s, mut m) = (settings(), Settings::default());
            change(&mut s, &mut m);
            generate(&model, &s, &tools(), &m)
        };
        let thin = run(&|s, _| s.thickness = 4.5);
        assert!(!thin.millable() && thin.operations.is_empty());
        assert_eq!(verdict(&thin, "Fits the block"), Verdict::Fail);
        assert_eq!(verdict(&run(&|_, m| m.travel_x = 25.0), "Within the machine's travel"), Verdict::Fail);
        assert_eq!(verdict(&run(&|_, m| m.travel_z = 5.0), "Z travel"), Verdict::Fail);
        assert_eq!(verdict(&run(&|s, _| (s.rough_tool, s.finish_tool) = (None, None)), "Tools"), Verdict::Fail);
        // Cutting length unknown: a warning. Too short: not millable.
        assert_eq!(verdict(&run(&|_, _| {}), "Roughing bit is long enough"), Verdict::Warn);
        let mut short = tools();
        short.iter_mut().filter_map(|t| t.mill.as_mut()).for_each(|m| m.reach = 3.0);
        let job = generate(&model, &settings(), &short, &Settings::default());
        assert_eq!(verdict(&job, "Finishing bit is long enough"), Verdict::Fail);
        // A ball nose leaves a fillet at the foot of a wall; an end mill does
        // not. Hard against the block's edge there is nothing to leave.
        assert_eq!(verdict(&run(&|_, _| {}), "Detail the bit can reach"), Verdict::Warn);
        let square = run(&|s, _| (s.finish_tool, s.offset_x) = (None, 0.0));
        assert_eq!(verdict(&square, "Detail the bit can reach"), Verdict::Ok);
    }

    #[test]
    fn follows_outlines_from_the_floor_up() {
        let flat = Some(ToolRef { kind: Kind::Endmill, dia: 3.0, angle: 0.0 });
        let around = SolidSettings { direction: Direction::Around, finish_tool: flat, ..settings() };
        // A step on top of the box, so that there are two levels of wall.
        let mut model = load("a.stl", box_stl(20.0, 10.0, 2.0).as_bytes()).unwrap();
        let top = load("a.stl", box_stl(10.0, 10.0, 2.0).as_bytes()).unwrap();
        model.triangles.extend(top.triangles.iter().map(|t| t.map(|p| [p[0], p[1], p[2] + 2.0])));
        let job = generate(&model, &around, &tools(), &Settings::default());
        assert!(job.millable(), "{:?}", job.checks);
        let walls = &job.operations[1];
        let mut levels: Vec<f64> = walls.paths.iter().map(|p| p[0][2]).collect();
        assert!(levels.is_sorted(), "from the floor up: {levels:?}");
        levels.dedup();
        assert_eq!(levels.len(), 2, "upright walls take one level each: {levels:?}");
        assert!((levels[0] + 4.0).abs() < 1e-3 && (levels[1] + 2.0).abs() < 0.1, "{levels:?}");
        // The last pass at the foot is a bit's radius off the box, not more.
        let foot: Vec<P3> = walls.paths.iter().rfind(|p| p[0][2] == levels[0]).unwrap().clone();
        for p in foot {
            let d = (10.0 - p[0]).max(p[0] - 30.0).max(0.0).hypot((10.0 - p[1]).max(p[1] - 20.0).max(0.0));
            assert!((d - 1.5).abs() < 0.02, "{p:?} is {d} from the box");
        }
        // Roughing leaves the floor finished.
        let lowest = job.operations[0].paths.iter().flatten().map(|p| p[2]).fold(0.0, f64::min);
        assert!((lowest + 4.0).abs() < 1e-3, "{lowest}");

        for bad in [
            SolidSettings { finish_tool: settings().finish_tool, ..around.clone() },
            SolidSettings { rough_tool: None, ..around.clone() },
        ] {
            let job = generate(&model, &bad, &tools(), &Settings::default());
            assert_eq!(verdict(&job, "Passes around the shapes"), Verdict::Fail);
        }
    }

    #[test]
    fn outlines_stop_at_the_edge_of_the_block() {
        let square = [[-1.0, -1.0], [5.0, -1.0], [5.0, 5.0], [-1.0, 5.0]];
        let runs = within(&square, [0.0, 0.0], [10.0, 10.0], -1.0);
        // Two sides are on the block, joined at their corner.
        assert_eq!((runs.len(), runs[0].len()), (1, 3));
        assert!(runs.iter().flatten().all(|p| p[0] >= 0.0 && p[1] >= 0.0 && p[2] == -1.0));
        let inside = within(&square, [-2.0, -2.0], [10.0, 10.0], 0.0);
        assert_eq!((inside.len(), inside[0].len()), (1, 5));
    }

    #[test]
    fn finds_overhangs_and_slots_too_narrow() {
        // A slab held over nothing: its underside faces down above the floor.
        let slab = load("a.stl", box_stl(20.0, 10.0, 2.0).as_bytes()).unwrap();
        let mut two = slab.clone();
        two.triangles.extend(slab.triangles.iter().map(|t| t.map(|p| [p[0], p[1], p[2] + 4.0])));
        let job = generate(&two, &settings(), &tools(), &Settings::default());
        assert_eq!(verdict(&job, "No overhangs"), Verdict::Warn);
        // Two blocks 1 mm apart: a 3 mm bit cannot go between them.
        let block = load("a.stl", box_stl(10.0, 10.0, 4.0).as_bytes()).unwrap();
        let mut pair = block.clone();
        pair.triangles.extend(block.triangles.iter().map(|t| t.map(|p| [p[0] + 11.0, p[1], p[2]])));
        let job = generate(&pair, &settings(), &tools(), &Settings::default());
        assert_eq!(verdict(&job, "Detail the bit can reach"), Verdict::Warn);
        assert!(job.surface.unwrap().left.iter().any(|&l| l));
    }
}
