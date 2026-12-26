//! RS-274X (Gerber) parser producing polygons.

use crate::geom::{self, Contour, Pt, Shapes};
use std::collections::HashMap;
use std::f64::consts::{PI, TAU};

#[derive(Debug, Clone, Default)]
pub struct GerberLayer {
    /// Final dark image.
    pub shapes: Shapes,
    /// Centre lines of every stroked path (used to recover board outlines).
    pub strokes: Vec<Vec<Pt>>,
    /// X2 `.FileFunction` attribute, if present.
    pub function: Option<String>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone)]
enum Aperture {
    Circle { d: f64, hole: f64 },
    /// Rectangle, obround, polygon or macro, as contours around the origin.
    Poly { contours: Vec<Contour>, hull: Contour },
}

impl Aperture {
    fn poly(contours: Vec<Contour>) -> Self {
        let hull = geom::convex_hull(contours.iter().flatten().copied().collect());
        Aperture::Poly { contours, hull }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Interp {
    Linear,
    Cw,
    Ccw,
}

struct Parser {
    scale: f64,
    decimals: (u32, u32),
    integers: (u32, u32),
    trailing_omitted: bool,
    incremental: bool,
    apertures: HashMap<u32, Aperture>,
    macros: HashMap<String, Vec<String>>,
    current: Option<u32>,
    pos: Pt,
    interp: Interp,
    single_quadrant: bool,
    last_op: u8,
    region: Option<Vec<Contour>>,
    dark: bool,
    pending: Vec<Contour>,
    image: Shapes,
    stroke: Vec<Pt>,
    sr: Option<StepRepeat>,
    out: GerberLayer,
}

struct StepRepeat {
    nx: u32,
    ny: u32,
    step: Pt,
    pending_start: usize,
    stroke_start: usize,
}

pub fn parse(text: &str) -> Result<GerberLayer, String> {
    let mut p = Parser {
        scale: 1.0,
        decimals: (6, 6),
        integers: (4, 4),
        trailing_omitted: false,
        incremental: false,
        apertures: HashMap::new(),
        macros: HashMap::new(),
        current: None,
        pos: [0.0, 0.0],
        interp: Interp::Linear,
        single_quadrant: false,
        last_op: 2,
        region: None,
        dark: true,
        pending: Vec::new(),
        image: Vec::new(),
        stroke: Vec::new(),
        sr: None,
        out: GerberLayer::default(),
    };
    let mut saw_format = false;
    let mut rest = text;
    while !rest.is_empty() {
        rest = rest.trim_start();
        if rest.is_empty() {
            break;
        }
        if let Some(r) = rest.strip_prefix('%') {
            let end = r.find('%').ok_or("unterminated % block")?;
            let block: String = r[..end].chars().filter(|c| *c != '\r' && *c != '\n').collect();
            rest = &r[end + 1..];
            saw_format |= block.starts_with("FS");
            p.extended(&block)?;
        } else {
            let end = rest.find('*').unwrap_or(rest.len());
            let word: String = rest[..end].chars().filter(|c| !c.is_control()).collect();
            rest = rest.get(end + 1..).unwrap_or("");
            if !p.command(word.trim())? {
                break;
            }
        }
    }
    if !saw_format {
        return Err("not a Gerber file (no %FS format statement)".into());
    }
    p.end_stroke();
    p.flush();
    p.out.shapes = std::mem::take(&mut p.image);
    Ok(p.out)
}

impl Parser {
    fn warn(&mut self, w: impl Into<String>) {
        let w = w.into();
        if !self.out.warnings.contains(&w) {
            self.out.warnings.push(w);
        }
    }

    /// Apply the pending objects of the current polarity to the image.
    fn flush(&mut self) {
        if self.pending.is_empty() {
            return;
        }
        let pending = std::mem::take(&mut self.pending);
        if self.dark {
            let mut all: Vec<Contour> = std::mem::take(&mut self.image).into_iter().flatten().collect();
            all.extend(pending);
            self.image = geom::union(&all);
        } else {
            self.image = geom::difference(&self.image, &pending);
        }
    }

    fn extended(&mut self, block: &str) -> Result<(), String> {
        let mut words = block.split('*').filter(|w| !w.is_empty());
        while let Some(w) = words.next() {
            if let Some(fs) = w.strip_prefix("FS") {
                self.trailing_omitted = fs.starts_with('T');
                self.incremental = fs.contains('I');
                for (axis, ints, decs) in [('X', 0usize, 0usize), ('Y', 1, 1)] {
                    let i = fs.find(axis).ok_or("bad FS statement")?;
                    let d: Vec<u32> = fs[i + 1..].chars().take(2).filter_map(|c| c.to_digit(10)).collect();
                    if d.len() != 2 {
                        return Err("bad FS statement".into());
                    }
                    if ints == 0 {
                        self.integers.0 = d[0];
                    } else {
                        self.integers.1 = d[0];
                    }
                    if decs == 0 {
                        self.decimals.0 = d[1];
                    } else {
                        self.decimals.1 = d[1];
                    }
                }
            } else if w == "MOMM" {
                self.scale = 1.0;
            } else if w == "MOIN" {
                self.scale = 25.4;
            } else if let Some(ad) = w.strip_prefix("ADD") {
                self.define_aperture(ad)?;
            } else if let Some(name) = w.strip_prefix("AM") {
                let body: Vec<String> = words.by_ref().map(str::to_string).collect();
                self.macros.insert(name.to_string(), body);
            } else if let Some(pol) = w.strip_prefix("LP") {
                self.flush();
                self.dark = pol != "C";
            } else if let Some(tf) = w.strip_prefix("TF.FileFunction,") {
                self.out.function = Some(tf.to_string());
            } else if let Some(sr) = w.strip_prefix("SR") {
                self.step_repeat(sr)?;
            } else if w.starts_with("AB") {
                return Err("aperture blocks (%AB) are not supported".into());
            } else if matches!(w, "LMX" | "LMY" | "LMXY")
                || (w.starts_with("LR") && w[2..].parse::<f64>().unwrap_or(0.0) != 0.0)
                || (w.starts_with("LS") && w[2..].parse::<f64>().unwrap_or(1.0) != 1.0)
            {
                return Err(format!("aperture transform %{w} is not supported"));
            } else if w == "IPNEG" {
                return Err("negative image polarity is not supported".into());
            }
        }
        Ok(())
    }

    fn step_repeat(&mut self, sr: &str) -> Result<(), String> {
        self.end_stroke();
        if let Some(s) = self.sr.take() {
            let block: Vec<Contour> = self.pending[s.pending_start..].to_vec();
            let strokes: Vec<Vec<Pt>> = self.out.strokes[s.stroke_start..].to_vec();
            for ix in 0..s.nx {
                for iy in 0..s.ny {
                    if ix == 0 && iy == 0 {
                        continue;
                    }
                    let d = [ix as f64 * s.step[0], iy as f64 * s.step[1]];
                    self.pending.extend(block.iter().map(|c| translate(c, d)));
                    self.out.strokes.extend(strokes.iter().map(|c| translate(c, d)));
                }
            }
        }
        if sr.is_empty() {
            return Ok(());
        }
        let get = |k: char| -> Option<f64> {
            let i = sr.find(k)?;
            let tail = &sr[i + 1..];
            let n = tail.find(|c: char| c.is_ascii_alphabetic()).unwrap_or(tail.len());
            tail[..n].parse().ok()
        };
        let nx = get('X').unwrap_or(1.0) as u32;
        let ny = get('Y').unwrap_or(1.0) as u32;
        if nx as u64 * ny as u64 > 10_000 {
            return Err("step and repeat count too large".into());
        }
        if nx > 1 || ny > 1 {
            self.sr = Some(StepRepeat {
                nx,
                ny,
                step: [get('I').unwrap_or(0.0) * self.scale, get('J').unwrap_or(0.0) * self.scale],
                pending_start: self.pending.len(),
                stroke_start: self.out.strokes.len(),
            });
        }
        Ok(())
    }

    fn define_aperture(&mut self, ad: &str) -> Result<(), String> {
        let split = ad.find(|c: char| !c.is_ascii_digit()).ok_or("bad aperture definition")?;
        let code: u32 = ad[..split].parse().map_err(|_| "bad aperture code")?;
        let (name, params) = match ad[split..].split_once(',') {
            Some((n, p)) => (n, p),
            None => (&ad[split..], ""),
        };
        let v: Vec<f64> = params
            .split('X')
            .filter(|s| !s.is_empty())
            .map(|s| s.trim().parse::<f64>().map_err(|_| format!("bad aperture parameter '{s}'")))
            .collect::<Result<_, _>>()?;
        let s = self.scale;
        let need = |n: usize| -> Result<(), String> {
            if v.len() < n { Err(format!("aperture D{code} is missing parameters")) } else { Ok(()) }
        };
        let with_hole = |outer: Contour, hole: Option<&f64>| {
            let mut c = vec![outer];
            if let Some(&h) = hole.filter(|h| **h > 0.0) {
                let mut inner = geom::circle([0.0, 0.0], h * s / 2.0);
                inner.reverse();
                c.push(inner);
            }
            c
        };
        let ap = match name {
            "C" => {
                need(1)?;
                Aperture::Circle { d: v[0] * s, hole: v.get(1).copied().unwrap_or(0.0) * s }
            }
            "R" => {
                need(2)?;
                let (w, h) = (v[0] * s / 2.0, v[1] * s / 2.0);
                Aperture::poly(with_hole(vec![[-w, -h], [w, -h], [w, h], [-w, h]], v.get(2)))
            }
            "O" => {
                need(2)?;
                let (w, h) = (v[0] * s, v[1] * s);
                let r = w.min(h) / 2.0;
                let (dx, dy) = ((w / 2.0 - r).max(0.0), (h / 2.0 - r).max(0.0));
                let mut pts = geom::circle([-dx, -dy], r);
                pts.extend(geom::circle([dx, dy], r));
                Aperture::poly(with_hole(geom::convex_hull(pts), v.get(2)))
            }
            "P" => {
                need(2)?;
                let n = (v[1] as usize).clamp(3, 64);
                let r = v[0] * s / 2.0;
                let rot = v.get(2).copied().unwrap_or(0.0).to_radians();
                let poly = (0..n)
                    .map(|i| {
                        let a = rot + TAU * i as f64 / n as f64;
                        [r * a.cos(), r * a.sin()]
                    })
                    .collect();
                Aperture::poly(with_hole(poly, v.get(3)))
            }
            _ => {
                let body = self.macros.get(name).ok_or(format!("unknown aperture template '{name}'"))?.clone();
                let contours = self.run_macro(&body, &v)?;
                Aperture::poly(contours)
            }
        };
        self.apertures.insert(code, ap);
        Ok(())
    }

    fn run_macro(&mut self, body: &[String], params: &[f64]) -> Result<Vec<Contour>, String> {
        let mut vars: HashMap<u32, f64> =
            params.iter().enumerate().map(|(i, v)| (i as u32 + 1, *v)).collect();
        let mut image: Shapes = Vec::new();
        for stmt in body {
            let stmt = stmt.trim();
            if stmt == "0" || stmt.starts_with("0 ") {
                continue;
            }
            if let Some(rest) = stmt.strip_prefix('$') {
                let (n, e) = rest.split_once('=').ok_or("bad macro assignment")?;
                let val = eval(e, &vars)?;
                vars.insert(n.trim().parse().map_err(|_| "bad macro variable")?, val);
                continue;
            }
            let f: Vec<f64> = stmt.split(',').map(|e| eval(e, &vars)).collect::<Result<_, _>>()?;
            let code = f[0] as i32;
            let at = |i: usize| f.get(i).copied().ok_or(format!("macro primitive {code} is too short"));
            let s = self.scale;
            let (exposure, contours, rot): (bool, Vec<Contour>, f64) = match code {
                1 => (
                    at(1)? != 0.0,
                    vec![geom::circle([at(3)? * s, at(4)? * s], at(2)?.abs() * s / 2.0)],
                    f.get(5).copied().unwrap_or(0.0),
                ),
                4 => {
                    let n = at(2)? as usize;
                    let mut pts = Vec::new();
                    for i in 0..n {
                        pts.push([at(3 + 2 * i)? * s, at(4 + 2 * i)? * s]);
                    }
                    (at(1)? != 0.0, vec![pts], at(3 + 2 * (n + 1))?)
                }
                5 => {
                    let n = (at(2)? as usize).clamp(3, 64);
                    let c = [at(3)? * s, at(4)? * s];
                    let r = at(5)? * s / 2.0;
                    let poly = (0..n)
                        .map(|i| {
                            let a = TAU * i as f64 / n as f64;
                            [c[0] + r * a.cos(), c[1] + r * a.sin()]
                        })
                        .collect();
                    (at(1)? != 0.0, vec![poly], at(6)?)
                }
                7 => {
                    // Thermal: ring with four gaps.
                    let c = [at(1)? * s, at(2)? * s];
                    let (ro, ri, gap) = (at(3)? * s / 2.0, at(4)? * s / 2.0, at(5)? * s / 2.0);
                    let mut inner = geom::circle(c, ri);
                    inner.reverse();
                    let ring = geom::union(&[geom::circle(c, ro), inner]);
                    let far = ro * 1.5;
                    let bars = [
                        rect(c[0] - far, c[1] - gap, c[0] + far, c[1] + gap),
                        rect(c[0] - gap, c[1] - far, c[0] + gap, c[1] + far),
                    ];
                    let t = geom::difference(&ring, &bars);
                    (true, t.into_iter().flatten().collect(), at(6)?)
                }
                20 => {
                    let w = at(2)? * s / 2.0;
                    let a = [at(3)? * s, at(4)? * s];
                    let b = [at(5)? * s, at(6)? * s];
                    let len = geom::dist(a, b);
                    let n = if len > 0.0 {
                        [-(b[1] - a[1]) / len * w, (b[0] - a[0]) / len * w]
                    } else {
                        [0.0, 0.0]
                    };
                    let quad = vec![
                        [a[0] + n[0], a[1] + n[1]],
                        [a[0] - n[0], a[1] - n[1]],
                        [b[0] - n[0], b[1] - n[1]],
                        [b[0] + n[0], b[1] + n[1]],
                    ];
                    (at(1)? != 0.0, vec![quad], at(7)?)
                }
                21 => {
                    let (w, h) = (at(2)? * s / 2.0, at(3)? * s / 2.0);
                    let c = [at(4)? * s, at(5)? * s];
                    (at(1)? != 0.0, vec![rect(c[0] - w, c[1] - h, c[0] + w, c[1] + h)], at(6)?)
                }
                _ => {
                    self.warn(format!("unsupported aperture macro primitive {code}"));
                    continue;
                }
            };
            // Primitives rotate about the macro origin.
            let (sin, cos) = rot.to_radians().sin_cos();
            let contours: Vec<Contour> = contours
                .into_iter()
                .map(|c| c.into_iter().map(|p| [p[0] * cos - p[1] * sin, p[0] * sin + p[1] * cos]).collect())
                .collect();
            // Thermals carry their own holes; everything else is a single solid.
            let contours: Vec<Contour> = if code == 7 {
                contours
            } else {
                contours.into_iter().map(geom::make_ccw).collect()
            };
            if exposure {
                let mut all: Vec<Contour> = image.into_iter().flatten().collect();
                all.extend(contours);
                image = geom::union(&all);
            } else {
                image = geom::difference(&image, &contours);
            }
        }
        Ok(image.into_iter().flatten().collect())
    }

    /// Returns false at end of file.
    fn command(&mut self, word: &str) -> Result<bool, String> {
        let mut w = word;
        // Leading G codes may be combined with coordinates.
        while let Some(rest) = w.strip_prefix('G') {
            let n = rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len());
            let code: u32 = rest[..n].parse().map_err(|_| format!("bad G code in '{word}'"))?;
            w = &rest[n..];
            match code {
                1 => self.interp = Interp::Linear,
                2 => self.interp = Interp::Cw,
                3 => self.interp = Interp::Ccw,
                4 => return Ok(true),
                36 => {
                    self.end_stroke();
                    self.region = Some(vec![Vec::new()]);
                }
                37 => {
                    for c in self.region.take().unwrap_or_default() {
                        if c.len() >= 3 {
                            self.pending.push(geom::make_ccw(c));
                        }
                    }
                }
                70 => self.scale = 25.4,
                71 => self.scale = 1.0,
                74 => self.single_quadrant = true,
                75 => self.single_quadrant = false,
                90 => self.incremental = false,
                91 => self.incremental = true,
                _ => {}
            }
        }
        if w.is_empty() {
            return Ok(true);
        }
        if w.starts_with('M') {
            return Ok(!matches!(w, "M02" | "M00" | "M2" | "M0"));
        }

        let (mut x, mut y, mut i, mut j, mut d) = (None, None, 0.0, 0.0, None);
        let mut chars = w.char_indices().peekable();
        while let Some((start, letter)) = chars.next() {
            let mut end = w.len();
            while let Some(&(k, c)) = chars.peek() {
                if c.is_ascii_alphabetic() {
                    end = k;
                    break;
                }
                chars.next();
            }
            let num = &w[start + 1..end];
            match letter {
                'X' => x = Some(self.coord(num, self.integers.0, self.decimals.0)?),
                'Y' => y = Some(self.coord(num, self.integers.1, self.decimals.1)?),
                'I' => i = self.coord(num, self.integers.0, self.decimals.0)?,
                'J' => j = self.coord(num, self.integers.1, self.decimals.1)?,
                'D' => d = Some(num.parse::<u32>().map_err(|_| format!("bad D code '{word}'"))?),
                _ => return Err(format!("unrecognised Gerber command '{word}'")),
            }
        }
        if let Some(code) = d
            && code >= 10 {
                self.end_stroke();
                if !self.apertures.contains_key(&code) {
                    return Err(format!("aperture D{code} used but not defined"));
                }
                self.current = Some(code);
                return Ok(true);
            }
        if x.is_none() && y.is_none() && d.is_none() {
            return Ok(true);
        }
        let target = if self.incremental {
            [self.pos[0] + x.unwrap_or(0.0), self.pos[1] + y.unwrap_or(0.0)]
        } else {
            [x.unwrap_or(self.pos[0]), y.unwrap_or(self.pos[1])]
        };
        let op = d.map(|c| c as u8).unwrap_or(self.last_op);
        self.last_op = op;
        match op {
            1 => self.draw(target, [i, j])?,
            2 => {
                self.end_stroke();
                if let Some(r) = self.region.as_mut() {
                    r.push(Vec::new());
                }
            }
            3 => {
                self.end_stroke();
                self.flash(target)?;
            }
            _ => return Err(format!("bad operation in '{word}'")),
        }
        self.pos = target;
        Ok(true)
    }

    fn coord(&self, s: &str, ints: u32, decs: u32) -> Result<f64, String> {
        let bad = || format!("bad coordinate '{s}'");
        if s.contains('.') {
            return Ok(s.parse::<f64>().map_err(|_| bad())? * self.scale);
        }
        let (sign, digits) = match s.strip_prefix('-') {
            Some(r) => (-1.0, r),
            None => (1.0, s.strip_prefix('+').unwrap_or(s)),
        };
        let mut v: f64 = digits.parse::<u64>().map_err(|_| bad())? as f64;
        if self.trailing_omitted {
            v *= 10f64.powi((ints + decs) as i32 - digits.len() as i32);
        }
        Ok(sign * v / 10f64.powi(decs as i32) * self.scale)
    }

    fn arc_points(&self, end: Pt, ij: Pt) -> Vec<Pt> {
        let start = self.pos;
        let cw = self.interp == Interp::Cw;
        let sweep_of = |c: Pt| {
            let a0 = (start[1] - c[1]).atan2(start[0] - c[0]);
            let a1 = (end[1] - c[1]).atan2(end[0] - c[0]);
            let mut sweep = a1 - a0;
            if cw && sweep > 0.0 {
                sweep -= TAU;
            }
            if !cw && sweep < 0.0 {
                sweep += TAU;
            }
            (a0, sweep)
        };
        let center = if self.single_quadrant {
            // Signs of I/J are implied: pick the centre giving a short, consistent arc.
            let mut best = ([0.0, 0.0], f64::MAX);
            for (sx, sy) in [(1.0, 1.0), (1.0, -1.0), (-1.0, 1.0), (-1.0, -1.0)] {
                let c = [start[0] + sx * ij[0].abs(), start[1] + sy * ij[1].abs()];
                let err = (geom::dist(c, start) - geom::dist(c, end)).abs();
                if sweep_of(c).1.abs() <= PI / 2.0 + 1e-3 && err < best.1 {
                    best = (c, err);
                }
            }
            best.0
        } else {
            [start[0] + ij[0], start[1] + ij[1]]
        };
        let (a0, mut sweep) = sweep_of(center);
        if geom::dist(start, end) < 1e-6 {
            sweep = if self.single_quadrant { 0.0 } else if cw { -TAU } else { TAU };
        }
        let r0 = geom::dist(center, start);
        let r1 = geom::dist(center, end);
        let n = geom::arc_segments(r0, sweep).max(1);
        let mut pts: Vec<Pt> = (1..n)
            .map(|k| {
                let t = k as f64 / n as f64;
                let a = a0 + sweep * t;
                let r = r0 + (r1 - r0) * t;
                [center[0] + r * a.cos(), center[1] + r * a.sin()]
            })
            .collect();
        pts.push(end);
        pts
    }

    fn draw(&mut self, target: Pt, ij: Pt) -> Result<(), String> {
        let pts = if self.interp == Interp::Linear { vec![target] } else { self.arc_points(target, ij) };
        if let Some(region) = self.region.as_mut() {
            let c = region.last_mut().expect("region has a contour");
            if c.is_empty() {
                c.push(self.pos);
            }
            c.extend(pts);
            return Ok(());
        }
        let ap = self.current.and_then(|c| self.apertures.get(&c)).ok_or("draw with no aperture selected")?;
        let mut a = self.pos;
        if self.stroke.is_empty() {
            self.stroke.push(a);
        }
        for b in pts {
            match ap {
                Aperture::Circle { d, .. } => {
                    if *d > 0.0 {
                        let mut h = geom::circle(a, d / 2.0);
                        h.extend(geom::circle(b, d / 2.0));
                        self.pending.push(geom::convex_hull(h));
                    }
                }
                Aperture::Poly { hull, .. } => {
                    let mut h = translate(hull, a);
                    h.extend(translate(hull, b));
                    self.pending.push(geom::convex_hull(h));
                }
            }
            self.stroke.push(b);
            a = b;
        }
        Ok(())
    }

    fn flash(&mut self, at: Pt) -> Result<(), String> {
        let ap = self.current.and_then(|c| self.apertures.get(&c)).ok_or("flash with no aperture selected")?;
        match ap {
            Aperture::Circle { d, hole } => {
                self.pending.push(geom::circle(at, d / 2.0));
                if *hole > 0.0 {
                    let mut h = geom::circle(at, hole / 2.0);
                    h.reverse();
                    self.pending.push(h);
                }
            }
            Aperture::Poly { contours, .. } => {
                self.pending.extend(contours.iter().map(|c| translate(c, at)));
            }
        }
        Ok(())
    }

    fn end_stroke(&mut self) {
        if self.stroke.len() > 1 {
            self.out.strokes.push(std::mem::take(&mut self.stroke));
        }
        self.stroke.clear();
    }
}

fn translate(c: &[Pt], d: Pt) -> Vec<Pt> {
    c.iter().map(|p| [p[0] + d[0], p[1] + d[1]]).collect()
}

fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Contour {
    vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1]]
}

/// Aperture macro arithmetic: `+ - x X /`, parentheses and `$n` variables.
fn eval(expr: &str, vars: &HashMap<u32, f64>) -> Result<f64, String> {
    let chars: Vec<char> = expr.chars().filter(|c| !c.is_whitespace()).collect();
    let mut pos = 0;
    let v = sum(&chars, &mut pos, vars, 0)?;
    if pos != chars.len() {
        return Err(format!("bad macro expression '{expr}'"));
    }
    Ok(v)
}

fn sum(c: &[char], p: &mut usize, vars: &HashMap<u32, f64>, depth: u8) -> Result<f64, String> {
    let mut v = product(c, p, vars, depth)?;
    while let Some(&op) = c.get(*p).filter(|o| matches!(o, '+' | '-')) {
        *p += 1;
        let r = product(c, p, vars, depth)?;
        v = if op == '+' { v + r } else { v - r };
    }
    Ok(v)
}

fn product(c: &[char], p: &mut usize, vars: &HashMap<u32, f64>, depth: u8) -> Result<f64, String> {
    let mut v = atom(c, p, vars, depth)?;
    while let Some(&op) = c.get(*p).filter(|o| matches!(o, 'x' | 'X' | '/')) {
        *p += 1;
        let r = atom(c, p, vars, depth)?;
        v = if op == '/' { v / r } else { v * r };
    }
    Ok(v)
}

fn atom(c: &[char], p: &mut usize, vars: &HashMap<u32, f64>, depth: u8) -> Result<f64, String> {
    if depth > 32 {
        return Err("macro expression too deeply nested".into());
    }
    match c.get(*p) {
        Some('-') => {
            *p += 1;
            Ok(-atom(c, p, vars, depth + 1)?)
        }
        Some('+') => {
            *p += 1;
            atom(c, p, vars, depth + 1)
        }
        Some('(') => {
            *p += 1;
            let v = sum(c, p, vars, depth + 1)?;
            if c.get(*p) != Some(&')') {
                return Err("unbalanced parentheses in macro".into());
            }
            *p += 1;
            Ok(v)
        }
        Some('$') => {
            *p += 1;
            let start = *p;
            while c.get(*p).is_some_and(|d| d.is_ascii_digit()) {
                *p += 1;
            }
            let n: u32 = c[start..*p].iter().collect::<String>().parse().map_err(|_| "bad macro variable")?;
            Ok(vars.get(&n).copied().unwrap_or(0.0))
        }
        _ => {
            let start = *p;
            while c.get(*p).is_some_and(|d| d.is_ascii_digit() || *d == '.') {
                *p += 1;
            }
            c[start..*p].iter().collect::<String>().parse().map_err(|_| "bad number in macro".into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::{total_area, Bounds};

    const HDR: &str = "%FSLAX46Y46*%\n%MOMM*%\n";

    #[test]
    fn flashes_and_draws() {
        let g = parse(&format!(
            "{HDR}%ADD10C,1.0*%\n%ADD11R,2X1*%\nD10*\nX0Y0D02*\nX5000000D01*\nD11*\nX0Y5000000D03*\nM02*\n"
        ))
        .unwrap();
        assert_eq!(g.shapes.len(), 2);
        let want = 5.0 + PI / 4.0 + 2.0;
        assert!((total_area(&g.shapes) - want).abs() < 0.03, "{}", total_area(&g.shapes));
        assert_eq!(g.strokes.len(), 1);
    }

    #[test]
    fn clear_polarity_and_regions() {
        let g = parse(&format!(
            "{HDR}G36*\nX0Y0D02*\nG01*\nX10000000D01*\nY10000000D01*\nX0D01*\nY0D01*\nG37*\n\
             %LPC*%\n%ADD10C,2*%\nD10*\nX5000000Y5000000D03*\nM02*\n"
        ))
        .unwrap();
        assert!((total_area(&g.shapes) - (100.0 - PI)).abs() < 0.05);
    }

    #[test]
    fn macro_and_arc_and_inches() {
        let g = parse(
            "%FSLAX26Y26*%\n%MOIN*%\n%AMBOX*\n$3=$1x2*\n21,1,$3,$2,0,0,0*%\n%ADD10BOX,0.05X0.1*%\n\
             D10*\nX1000000Y0D03*\nM02*\n",
        )
        .unwrap();
        assert!((total_area(&g.shapes) - 2.54 * 2.54).abs() < 1e-3);
        let g = parse(&format!(
            "{HDR}%ADD10C,0.2*%\nD10*\nG75*\nX10000000Y0D02*\nG03*\nX-10000000Y0I-10000000J0D01*\nM02*\n"
        ))
        .unwrap();
        let b = Bounds::of(geom::shapes_points(&g.shapes));
        assert!((b.max[1] - 10.1).abs() < 0.01 && b.min[1] > -0.11, "{b:?}");
    }

    #[test]
    fn expressions() {
        let v = HashMap::from([(1, 2.0)]);
        assert_eq!(eval("$1+$1x(3-1)/2", &v).unwrap(), 4.0);
        assert_eq!(eval("-$1", &v).unwrap(), -2.0);
    }

    #[test]
    fn rejects_non_gerber() {
        assert!(parse("hello world").is_err());
    }
}
