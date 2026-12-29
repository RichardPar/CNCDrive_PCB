//! Read the shapes of an ASCII DXF drawing, grouped by its layers, in
//! millimetres.

use super::svg::{Drawing, Layer, Path, TOLERANCE};
use crate::geom::{Bounds, Pt, dist};
use std::collections::{BTreeMap, HashMap};
use std::f64::consts::{PI, TAU};

const MAX_BYTES: usize = 24 << 20;
const MAX_POINTS: usize = 500_000;
const MAX_LAYERS: usize = 200;
/// Blocks inside blocks, and copies placed by them.
const MAX_DEPTH: usize = 8;
const MAX_ENTITIES: usize = 200_000;
/// Line ends this close are taken to meet, mm.
const JOIN: f64 = 0.02;

type Pair<'a> = (i32, &'a str);

/// An entity: its type and the group codes that follow.
struct Entity<'a> {
    kind: &'a str,
    codes: Vec<Pair<'a>>,
    /// The vertices of a POLYLINE.
    vertices: Vec<Entity<'a>>,
}

impl<'a> Entity<'a> {
    fn text(&self, code: i32) -> Option<&'a str> {
        self.codes.iter().find(|c| c.0 == code).map(|c| c.1)
    }

    fn num(&self, code: i32) -> Option<f64> {
        self.text(code)?.parse().ok().filter(|v: &f64| v.is_finite())
    }

    fn get(&self, code: i32) -> f64 {
        self.num(code).unwrap_or(0.0)
    }

    fn flags(&self) -> i64 {
        self.get(70) as i64
    }

    fn all(&self, code: i32) -> impl Iterator<Item = f64> {
        self.codes.iter().filter(move |c| c.0 == code).filter_map(|c| c.1.parse().ok())
    }

    fn point(&self) -> Pt {
        [self.get(10), self.get(20)]
    }

    /// Drawn seen from behind, which mirrors X.
    fn mirrored(&self) -> bool {
        self.num(230).is_some_and(|z| z < 0.0)
    }
}

struct Block<'a> {
    base: Pt,
    entities: Vec<Entity<'a>>,
}

/// `p' = (a x + c y + e, b x + d y + f)`
#[derive(Clone, Copy)]
struct Map([f64; 6]);

impl Map {
    fn apply(&self, p: Pt) -> Pt {
        let [a, b, c, d, e, f] = self.0;
        [a * p[0] + c * p[1] + e, b * p[0] + d * p[1] + f]
    }

    /// `other` first, then `self`.
    fn then(&self, other: Map) -> Map {
        let [a, b, c, d, ..] = self.0;
        let [oa, ob, oc, od, oe, of] = other.0;
        let [e, f] = self.apply([oe, of]);
        Map([a * oa + c * ob, b * oa + d * ob, a * oc + c * od, b * oc + d * od, e, f])
    }

    /// The most a length can grow.
    fn scale(&self) -> f64 {
        let [a, b, c, d, ..] = self.0;
        a.hypot(b).max(c.hypot(d))
    }
}

struct Reader<'a> {
    blocks: HashMap<&'a str, Block<'a>>,
    layers: Vec<Layer>,
    skipped: BTreeMap<&'static str, usize>,
    points: usize,
    entities: usize,
}

pub fn parse(text: &str) -> Result<Drawing, String> {
    if text.len() > MAX_BYTES {
        return Err("the DXF is larger than 24 MB".into());
    }
    if text.starts_with("AutoCAD Binary DXF") {
        return Err("this is a binary DXF; save it as ASCII (text) DXF".into());
    }
    let pairs = pairs(text)?;
    let mut warnings = Vec::new();
    let mut units = 0;
    let mut hidden: Vec<&str> = Vec::new();
    let mut blocks = HashMap::new();
    let mut drawn = Vec::new();

    let mut i = 0;
    let mut section = "";
    while i < pairs.len() {
        match pairs[i] {
            (0, "SECTION") => {
                section = pairs.get(i + 1).filter(|p| p.0 == 2).map_or("", |p| p.1);
                i += 2;
            }
            (0, "ENDSEC") => {
                section = "";
                i += 1;
            }
            (9, "$INSUNITS") if section == "HEADER" => {
                units = pairs.get(i + 1).and_then(|p| p.1.parse().ok()).unwrap_or(0);
                i += 2;
            }
            (0, "LAYER") if section == "TABLES" => {
                let (e, next) = entity(&pairs, i);
                // A negative colour is a layer switched off; flag 1 is frozen.
                if e.get(62) < 0.0 || e.flags() & 1 != 0 {
                    hidden.extend(e.text(2));
                }
                i = next;
            }
            (0, "BLOCK") if section == "BLOCKS" => {
                let (head, mut next) = entity(&pairs, i);
                let mut entities = Vec::new();
                while next < pairs.len() && pairs[next] != (0, "ENDBLK") {
                    let (e, after) = whole(&pairs, next);
                    entities.push(e);
                    next = after;
                }
                if let Some(name) = head.text(2) {
                    blocks.insert(name, Block { base: head.point(), entities });
                }
                i = next + 1;
            }
            (0, _) if section == "ENTITIES" => {
                let (e, next) = whole(&pairs, i);
                // Group 67 marks the title block and such, drawn on paper.
                if e.get(67) != 1.0 {
                    drawn.push(e);
                }
                i = next;
            }
            _ => i += 1,
        }
    }

    let unit = match units {
        1 => 25.4,
        2 => 304.8,
        4 => 1.0,
        5 => 10.0,
        6 => 1000.0,
        9 => 0.0254,
        10 => 914.4,
        13 => 0.001,
        14 => 100.0,
        _ => {
            warnings.push("The drawing does not say its units, so millimetres are assumed. If it is in inches, set the scale to 2540 %.".into());
            1.0
        }
    };

    let mut reader = Reader { blocks, layers: Vec::new(), skipped: BTreeMap::new(), points: 0, entities: 0 };
    let map = Map([unit, 0.0, 0.0, unit, 0.0, 0.0]);
    for e in &drawn {
        reader.draw(e, map, None, 0)?;
    }
    for layer in &mut reader.layers {
        layer.hidden = hidden.contains(&layer.name.as_str());
        layer.paths = join(std::mem::take(&mut layer.paths));
    }
    reader.layers.retain(|l| !l.paths.is_empty());
    for (what, n) in &reader.skipped {
        warnings.push(format!("{n} {what}"));
    }

    // The drawing's own origin means nothing on the table: measure from the
    // lower-left corner of what is drawn.
    let all = reader.layers.iter().flat_map(|l| &l.paths).flat_map(|p| p.points.iter().copied());
    let b = Bounds::of(all);
    if reader.layers.is_empty() {
        return Err("no lines, arcs or curves found in the DXF".into());
    }
    if b.width() > 10_000.0 || b.height() > 10_000.0 {
        return Err("the drawing is over 10 m across; check its units".into());
    }
    for p in reader.layers.iter_mut().flat_map(|l| &mut l.paths).flat_map(|p| &mut p.points) {
        *p = [p[0] - b.min[0], p[1] - b.min[1]];
    }
    Ok(Drawing { width: b.width(), height: b.height(), layers: reader.layers, warnings })
}

/// The file as (group code, value) pairs.
fn pairs(text: &str) -> Result<Vec<Pair<'_>>, String> {
    let mut lines = text.lines();
    let mut out = Vec::new();
    while let Some(code) = lines.next() {
        let code = code.trim();
        if code.is_empty() {
            continue;
        }
        let code: i32 = code.parse().map_err(|_| "this is not a readable ASCII DXF".to_string())?;
        let value = lines.next().ok_or("the DXF ends part way through")?.trim();
        // 999 is a comment.
        if code != 999 {
            out.push((code, value));
        }
        if (code, value) == (0, "EOF") {
            break;
        }
    }
    if !out.contains(&(0, "SECTION")) {
        return Err("this is not a DXF file".into());
    }
    Ok(out)
}

/// The entity starting at `i`, and where the next one starts.
fn entity<'a>(pairs: &[Pair<'a>], i: usize) -> (Entity<'a>, usize) {
    let end = pairs[i + 1..].iter().position(|p| p.0 == 0).map_or(pairs.len(), |n| i + 1 + n);
    (Entity { kind: pairs[i].1, codes: pairs[i + 1..end].to_vec(), vertices: Vec::new() }, end)
}

/// Like `entity`, taking the vertices of a POLYLINE with it.
fn whole<'a>(pairs: &[Pair<'a>], i: usize) -> (Entity<'a>, usize) {
    let (mut e, mut next) = entity(pairs, i);
    if e.kind == "POLYLINE" {
        while next < pairs.len() && pairs[next].1 == "VERTEX" {
            let (v, after) = entity(pairs, next);
            e.vertices.push(v);
            next = after;
        }
        if next < pairs.len() && pairs[next].1 == "SEQEND" {
            next = entity(pairs, next).1;
        }
    }
    (e, next)
}

/// Points round an arc from `from` through `sweep` radians, close enough to the
/// curve once mapped.
fn arc(centre: Pt, rx: Pt, ry: Pt, from: f64, sweep: f64, scale: f64) -> Vec<Pt> {
    let r = (rx[0].hypot(rx[1]).max(ry[0].hypot(ry[1])) * scale).max(TOLERANCE);
    let step = 2.0 * (1.0 - TOLERANCE / r).clamp(-1.0, 1.0).acos();
    // At least sixteen to a turn, so that a small circle is still round.
    let n = (sweep.abs() / step.min(TAU / 16.0)).ceil().clamp(1.0, 20_000.0) as usize;
    (0..=n)
        .map(|i| {
            let t = from + sweep * i as f64 / n as f64;
            let (s, c) = t.sin_cos();
            [centre[0] + rx[0] * c + ry[0] * s, centre[1] + rx[1] * c + ry[1] * s]
        })
        .collect()
}

/// The path through polyline vertices, each with the bulge of the piece that
/// follows it: the tangent of a quarter of the angle that piece turns through.
fn bulged(vertices: &[(Pt, f64)], closed: bool, scale: f64) -> Vec<Pt> {
    let mut out: Vec<Pt> = Vec::new();
    let n = vertices.len();
    let pieces = if closed { n } else { n.saturating_sub(1) };
    for i in 0..pieces {
        let (a, bulge) = vertices[i];
        let b = vertices[(i + 1) % n].0;
        out.push(a);
        let chord = dist(a, b);
        if bulge.abs() < 1e-9 || chord < 1e-9 || out.len() > MAX_POINTS {
            continue;
        }
        let sweep = 4.0 * bulge.atan();
        // Centre: off the middle of the chord, to its left for a turn that way.
        let h = (1.0 - bulge * bulge) / (4.0 * bulge);
        let c = [(a[0] + b[0]) / 2.0 - (b[1] - a[1]) * h, (a[1] + b[1]) / 2.0 + (b[0] - a[0]) * h];
        let r = dist(a, c);
        let from = (a[1] - c[1]).atan2(a[0] - c[0]);
        let points = arc(c, [r, 0.0], [0.0, r], from, sweep, scale);
        out.extend(&points[1..points.len() - 1]);
    }
    if !closed {
        out.extend(vertices.last().map(|v| v.0));
    }
    out
}

/// A point on a B-spline, by de Boor's method, with weights.
fn spline_at(degree: usize, knots: &[f64], control: &[[f64; 3]], t: f64) -> Pt {
    let n = control.len();
    let mut k = degree;
    while k < n - 1 && t >= knots[k + 1] {
        k += 1;
    }
    let mut d: Vec<[f64; 3]> = (0..=degree).map(|j| control[k - degree + j]).collect();
    for r in 1..=degree {
        for j in (r..=degree).rev() {
            let i = k - degree + j;
            let span = knots[i + degree + 1 - r] - knots[i];
            let a = if span.abs() < 1e-12 { 0.0 } else { (t - knots[i]) / span };
            d[j] = std::array::from_fn(|c| (1.0 - a) * d[j - 1][c] + a * d[j][c]);
        }
    }
    let [x, y, w] = d[degree];
    [x / w, y / w]
}

/// Add points from `a` to `b` of a curve until straight pieces stay on it.
fn refine(out: &mut Vec<Pt>, at: &dyn Fn(f64) -> Pt, a: (f64, Pt), b: (f64, Pt), depth: u32) {
    let t = (a.0 + b.0) / 2.0;
    let m = at(t);
    let straight = [(a.1[0] + b.1[0]) / 2.0, (a.1[1] + b.1[1]) / 2.0];
    if depth >= 12 || dist(m, straight) <= TOLERANCE || out.len() > MAX_POINTS {
        out.push(b.1);
        return;
    }
    refine(out, at, a, (t, m), depth + 1);
    refine(out, at, (t, m), b, depth + 1);
}

fn spline(e: &Entity, map: Map) -> Option<Vec<Pt>> {
    let degree = e.get(71) as usize;
    let knots: Vec<f64> = e.all(40).collect();
    let weights: Vec<f64> = e.all(41).collect();
    // Weighted points map along with the curve.
    let control: Vec<[f64; 3]> = e
        .all(10)
        .zip(e.all(20))
        .enumerate()
        .map(|(i, (x, y))| {
            let p = map.apply([x, y]);
            let w = weights.get(i).copied().filter(|w| *w > 0.0).unwrap_or(1.0);
            [p[0] * w, p[1] * w, w]
        })
        .collect();
    if (1..=11).contains(&degree) && control.len() > degree && knots.len() == control.len() + degree + 1 {
        let at = |t: f64| spline_at(degree, &knots, &control, t);
        let mut out = vec![at(knots[degree])];
        for k in degree..control.len() {
            let (from, to) = (knots[k], knots[k + 1]);
            if to - from < 1e-12 {
                continue;
            }
            // A few pieces first, so that an S bend is not mistaken for a line.
            for i in 0..4 {
                let t0 = from + (to - from) * i as f64 / 4.0;
                let t1 = from + (to - from) * (i + 1) as f64 / 4.0;
                let (a, b) = ((t0, at(t0)), (t1, at(t1)));
                refine(&mut out, &at, a, b, 0);
            }
        }
        return Some(out);
    }
    // Only the points it passes through: join them with straight lines.
    let fit: Vec<Pt> = e.all(11).zip(e.all(21)).map(|(x, y)| map.apply([x, y])).collect();
    (fit.len() > 1).then_some(fit)
}

impl<'a> Reader<'a> {
    fn add(&mut self, layer: &str, mut points: Vec<Pt>, mut closed: bool) -> Result<(), String> {
        points.dedup_by(|a, b| dist(*a, *b) < 1e-6);
        if points.len() > 2 && dist(points[0], points[points.len() - 1]) < JOIN {
            points.pop();
            closed = true;
        }
        if points.len() < 2 || !points.iter().all(|p| p[0].is_finite() && p[1].is_finite()) {
            return Ok(());
        }
        self.points += points.len();
        if self.points > MAX_POINTS {
            return Err("the drawing is too detailed; simplify it".into());
        }
        let closed = closed && points.len() > 2;
        let at = match self.layers.iter().position(|l| l.name == layer) {
            Some(i) => i,
            None => {
                if self.layers.len() >= MAX_LAYERS {
                    return Err("the drawing has too many layers".into());
                }
                self.layers.push(Layer { name: layer.into(), color: None, hidden: false, paths: Vec::new() });
                self.layers.len() - 1
            }
        };
        self.layers[at].paths.push(Path { points, closed, width: 0.0 });
        Ok(())
    }

    /// `inherit` is the layer of the block reference being drawn.
    fn draw(&mut self, e: &Entity<'a>, map: Map, inherit: Option<&str>, depth: usize) -> Result<(), String> {
        self.entities += 1;
        if self.entities > MAX_ENTITIES {
            return Err("the drawing has too many objects".into());
        }
        // Inside a block, layer 0 means "wherever the block is placed".
        let layer = match (e.text(8).unwrap_or("0"), inherit) {
            ("0", Some(outer)) => outer,
            (own, _) => own,
        };
        let flip = Map([-1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
        // These are positioned in the plane they are drawn on, which an
        // extrusion downwards sees from behind.
        let flat = if e.mirrored() { map.then(flip) } else { map };
        let mapped = |m: Map, points: Vec<Pt>| points.into_iter().map(|p| m.apply(p)).collect::<Vec<_>>();
        match e.kind {
            "LINE" => {
                let ends = vec![e.point(), [e.get(11), e.get(21)]];
                self.add(layer, mapped(map, ends), false)?;
            }
            "CIRCLE" | "ARC" => {
                let r = e.get(40);
                if r <= 0.0 {
                    return Ok(());
                }
                let (from, sweep) = if e.kind == "ARC" {
                    let from = e.get(50).to_radians();
                    let sweep = (e.get(51).to_radians() - from).rem_euclid(TAU);
                    (from, if sweep < 1e-9 { TAU } else { sweep })
                } else {
                    (0.0, TAU)
                };
                let points = arc(e.point(), [r, 0.0], [0.0, r], from, sweep, flat.scale());
                self.add(layer, mapped(flat, points), e.kind == "CIRCLE")?;
            }
            "ELLIPSE" => {
                // Unlike a circle, given in world coordinates.
                let major = [e.get(11), e.get(21)];
                let k = e.get(40) * if e.mirrored() { -1.0 } else { 1.0 };
                let minor = [-major[1] * k, major[0] * k];
                let from = e.get(41);
                let mut sweep = (e.num(42).unwrap_or(TAU) - from).rem_euclid(TAU);
                if sweep < 1e-9 {
                    sweep = TAU;
                }
                let points = arc(e.point(), major, minor, from, sweep, map.scale());
                self.add(layer, mapped(map, points), sweep > TAU - 1e-6)?;
            }
            "LWPOLYLINE" => {
                let mut vertices: Vec<(Pt, f64)> = Vec::new();
                for &(code, value) in &e.codes {
                    let v: f64 = value.parse().unwrap_or(0.0);
                    match code {
                        10 => vertices.push(([v, 0.0], 0.0)),
                        20 => vertices.last_mut().into_iter().for_each(|p| p.0[1] = v),
                        42 => vertices.last_mut().into_iter().for_each(|p| p.1 = v),
                        _ => {}
                    }
                }
                let closed = e.flags() & 1 != 0;
                let points = bulged(&vertices, closed, flat.scale());
                self.add(layer, mapped(flat, points), closed)?;
            }
            "POLYLINE" => {
                // 16 and 64 are surface meshes.
                if e.flags() & (16 | 64) != 0 {
                    *self.skipped.entry("3D mesh(es) skipped.").or_default() += 1;
                    return Ok(());
                }
                let vertices: Vec<(Pt, f64)> =
                    e.vertices.iter().filter(|v| v.flags() & 16 == 0).map(|v| (v.point(), v.get(42))).collect();
                let closed = e.flags() & 1 != 0;
                let points = bulged(&vertices, closed, flat.scale());
                self.add(layer, mapped(flat, points), closed)?;
            }
            "SPLINE" => {
                if let Some(points) = spline(e, map) {
                    self.add(layer, points, e.flags() & 1 != 0)?;
                }
            }
            "INSERT" => {
                let Some(name) = e.text(2) else { return Ok(()) };
                if depth >= MAX_DEPTH {
                    return Err("the blocks in the drawing are nested too deeply".into());
                }
                // Taken out while it is drawn, so it cannot contain itself.
                let Some(block) = self.blocks.remove(name) else { return Ok(()) };
                let (sx, sy) = (e.num(41).unwrap_or(1.0), e.num(42).unwrap_or(1.0));
                let (s, c) = (e.get(50) * PI / 180.0).sin_cos();
                let at = e.point();
                let (columns, rows) = (e.get(70).clamp(1.0, 100.0) as usize, e.get(71).clamp(1.0, 100.0) as usize);
                let mut result = Ok(());
                for (column, row) in (0..columns).flat_map(|i| (0..rows).map(move |j| (i, j))) {
                    let off = [column as f64 * e.get(44), row as f64 * e.get(45)];
                    let origin = [at[0] + c * off[0] - s * off[1], at[1] + s * off[0] + c * off[1]];
                    let place = Map([c * sx, s * sx, -s * sy, c * sy, origin[0], origin[1]])
                        .then(Map([1.0, 0.0, 0.0, 1.0, -block.base[0], -block.base[1]]));
                    for inner in &block.entities {
                        result = result.and_then(|()| self.draw(inner, flat.then(place), Some(layer), depth + 1));
                    }
                }
                self.blocks.insert(name, block);
                result?;
            }
            "TEXT" | "MTEXT" | "ATTRIB" | "ATTDEF" => {
                *self.skipped.entry("piece(s) of text skipped: explode text to lines in the drawing program.").or_default() += 1;
            }
            "DIMENSION" | "LEADER" | "HATCH" => {
                *self.skipped.entry("dimension(s) or hatch(es) skipped.").or_default() += 1;
            }
            "POINT" | "VIEWPORT" | "SEQEND" => {}
            _ => *self.skipped.entry("other object(s) skipped: only lines, arcs, circles and curves are cut.").or_default() += 1,
        }
        Ok(())
    }
}

/// Make outlines out of separate lines and arcs that meet end to end, which is
/// how many programs draw a shape.
fn join(paths: Vec<Path>) -> Vec<Path> {
    let (mut out, open): (Vec<Path>, Vec<Path>) = paths.into_iter().partition(|p| p.closed);
    // Ends by the square of the grid they fall in.
    let cell = |p: Pt| ((p[0] / JOIN).round() as i64, (p[1] / JOIN).round() as i64);
    let mut ends: HashMap<(i64, i64), Vec<usize>> = HashMap::new();
    for (i, p) in open.iter().enumerate() {
        for end in [p.points[0], p.points[p.points.len() - 1]] {
            ends.entry(cell(end)).or_default().push(i);
        }
    }
    let mut used = vec![false; open.len()];
    for first in 0..open.len() {
        if used[first] {
            continue;
        }
        used[first] = true;
        let mut chain = open[first].points.clone();
        // Grow from the far end, then turn round and grow from the other.
        for _ in 0..2 {
            'grow: loop {
                let end = chain[chain.len() - 1];
                let (x, y) = cell(end);
                for (dx, dy) in (-1..=1).flat_map(|dx| (-1..=1).map(move |dy| (dx, dy))) {
                    let Some(near) = ends.get_mut(&(x + dx, y + dy)) else { continue };
                    near.retain(|&i| !used[i]);
                    for &i in near.iter() {
                        let p = &open[i].points;
                        if dist(p[0], end) <= JOIN {
                            chain.extend(&p[1..]);
                        } else if dist(p[p.len() - 1], end) <= JOIN {
                            chain.extend(p.iter().rev().skip(1));
                        } else {
                            continue;
                        }
                        used[i] = true;
                        continue 'grow;
                    }
                }
                break;
            }
            chain.reverse();
        }
        let closed = chain.len() > 3 && dist(chain[0], chain[chain.len() - 1]) <= JOIN;
        if closed {
            chain.pop();
        }
        out.push(Path { points: chain, closed, width: 0.0 });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flat::svg::as_circle;

    /// A file from "code value" lines.
    fn dxf(units: &str, blocks: &str, entities: &str) -> String {
        let lines = |s: &str| {
            s.split(',')
                .filter(|p| !p.trim().is_empty())
                .map(|p| p.trim().split_once(' ').map(|(c, v)| format!("{c}\n{v}\n")).unwrap())
                .collect::<String>()
        };
        lines(&format!(
            "0 SECTION,2 HEADER,9 $INSUNITS,70 {units},0 ENDSEC,0 SECTION,2 TABLES,0 LAYER,2 off,62 -3,0 ENDSEC,\
             0 SECTION,2 BLOCKS,{blocks}0 ENDSEC,0 SECTION,2 ENTITIES,{entities}0 ENDSEC,0 EOF"
        ))
    }

    fn near(a: f64, b: f64) -> bool {
        (a - b).abs() < 0.03
    }

    fn extent(p: &Path) -> (f64, f64) {
        let b = Bounds::of(p.points.iter().copied());
        (b.width(), b.height())
    }

    #[test]
    fn separate_lines_and_arcs_make_one_outline() {
        // A slot: two lines and two half circles, in no particular order.
        let d = parse(&dxf(
            "4",
            "",
            "0 LINE,8 cut,10 0,20 0,11 20,21 0,0 ARC,8 cut,10 0,20 5,40 5,50 90,51 270,\
             0 LINE,8 cut,10 0,20 10,11 20,21 10,0 ARC,8 cut,10 20,20 5,40 5,50 270,51 90,\
             0 CIRCLE,8 off,10 10,20 5,40 2,0 TEXT,8 cut,1 hello,",
        ))
        .unwrap();
        assert_eq!(d.layers.iter().map(|l| (l.name.as_str(), l.hidden)).collect::<Vec<_>>(), [("cut", false), ("off", true)]);
        assert_eq!(d.layers[0].paths.len(), 1);
        let slot = &d.layers[0].paths[0];
        let (w, h) = extent(slot);
        assert!(slot.closed && near(w, 30.0) && near(h, 10.0), "{w} {h}");
        let (_, r) = as_circle(&d.layers[1].paths[0]).unwrap();
        assert!(near(r, 2.0));
        assert!(d.warnings.iter().any(|w| w.contains("text")));
    }

    #[test]
    fn polylines_bulge_and_blocks_are_placed() {
        // Bulge 1 is a half circle; the block is a unit square, placed twice
        // as big and on the layer of the reference.
        let d = parse(&dxf(
            "1",
            "0 BLOCK,2 sq,10 0,20 0,0 LWPOLYLINE,8 0,70 1,10 0,20 0,10 1,20 0,10 1,20 1,10 0,20 1,0 ENDBLK,",
            "0 LWPOLYLINE,8 a,10 0,20 0,42 1,10 2,20 0,0 INSERT,8 b,2 sq,10 5,20 0,41 2,42 2,50 90,",
        ))
        .unwrap();
        // Inches.
        let (w, h) = extent(&d.layers[0].paths[0]);
        assert!(near(w, 50.8) && near(h, 25.4), "{w} {h}");
        assert_eq!(d.layers[1].name, "b");
        let (w, h) = extent(&d.layers[1].paths[0]);
        assert!(d.layers[1].paths[0].closed && near(w, 50.8) && near(h, 50.8));
    }

    #[test]
    fn splines_ellipses_and_old_polylines() {
        let d = parse(&dxf(
            "0",
            "",
            // A quadratic Bézier written as a spline: its top is half way up.
            "0 SPLINE,8 s,70 0,71 2,40 0,40 0,40 0,40 1,40 1,40 1,10 0,20 0,10 10,20 20,10 20,20 0,\
             0 ELLIPSE,8 e,10 0,20 0,11 10,21 0,40 0.5,41 0,42 6.283185307,\
             0 POLYLINE,8 p,70 1,0 VERTEX,10 0,20 0,0 VERTEX,10 4,20 0,0 VERTEX,10 4,20 3,0 SEQEND,",
        ))
        .unwrap();
        let (w, h) = extent(&d.layers[0].paths[0]);
        assert!(near(w, 20.0) && near(h, 10.0), "{w} {h}");
        assert_eq!(extent(&d.layers[1].paths[0]), (20.0, 10.0));
        assert!(d.layers[1].paths[0].closed && d.layers[2].paths[0].closed);
        assert!(d.warnings[0].contains("millimetres"));
        assert!(parse("AutoCAD Binary DXF\r\n").is_err());
        assert!(parse("<svg/>").is_err());
    }
}
