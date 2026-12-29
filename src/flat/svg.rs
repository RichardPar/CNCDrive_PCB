//! Read the shapes of an SVG drawing, grouped into its layers, in millimetres
//! with Y up.

use crate::geom::{Pt, dist};
use roxmltree::{Document, Node};
use serde::Serialize;
use std::collections::BTreeMap;
use svgtypes::{Color, Length, LengthUnit, PointsParser, SimplePathSegment, SimplifyingPathParser, Transform, ViewBox};

const INKSCAPE: &str = "http://www.inkscape.org/namespaces/inkscape";
/// Furthest a straight piece may stray from the curve it stands for, mm at the
/// size drawn. Fine enough that a drawing scaled up stays smooth.
pub(super) const TOLERANCE: f64 = 0.005;
const MAX_BYTES: usize = 8 << 20;
const MAX_NODES: u32 = 200_000;
const MAX_DEPTH: usize = 100;
const MAX_POINTS: usize = 500_000;
const MAX_LAYERS: usize = 200;

#[derive(Debug, Clone, Serialize)]
pub struct Path {
    /// A closed path does not repeat its first point.
    pub points: Vec<Pt>,
    pub closed: bool,
    /// How thick the line is drawn, mm; 0 where there is none.
    pub width: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Layer {
    pub name: String,
    /// The first colour found in it, to tell layers apart on screen.
    pub color: Option<String>,
    pub hidden: bool,
    pub paths: Vec<Path>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Drawing {
    /// The page, mm.
    pub width: f64,
    pub height: f64,
    pub layers: Vec<Layer>,
    pub warnings: Vec<String>,
}

/// How layers are told apart in a drawing.
#[derive(Clone, Copy, PartialEq)]
enum Grouping {
    Inkscape,
    Groups,
    Colour,
}

#[derive(Clone)]
struct Style {
    transform: Transform,
    stroke: Option<String>,
    fill: Option<String>,
    /// In drawing units; SVG draws 1 where nothing is said.
    stroke_width: f64,
    /// Name of the layer this element belongs to, if groups decide that.
    layer: Option<String>,
    hidden: bool,
}

struct Reader {
    grouping: Grouping,
    layers: Vec<Layer>,
    classes: BTreeMap<String, String>,
    skipped: BTreeMap<&'static str, usize>,
    points: usize,
}

pub fn parse(text: &str) -> Result<Drawing, String> {
    if text.len() > MAX_BYTES {
        return Err("the SVG is larger than 8 MB".into());
    }
    let options = roxmltree::ParsingOptions { allow_dtd: true, nodes_limit: MAX_NODES, ..Default::default() };
    let doc = Document::parse_with_options(text, options).map_err(|e| format!("not a readable SVG: {e}"))?;
    let root = doc.root_element();
    if root.tag_name().name() != "svg" {
        return Err("this is not an SVG file".into());
    }
    let mut warnings = Vec::new();
    let (width, height, transform) = page(root, &mut warnings)?;

    let inkscape = root.descendants().any(|n| n.attribute((INKSCAPE, "groupmode")) == Some("layer"));
    let holder = group_holder(root);
    let grouping = if inkscape {
        Grouping::Inkscape
    } else if holder.children().any(|c| c.has_tag_name_local("g")) {
        Grouping::Groups
    } else {
        Grouping::Colour
    };
    let mut reader = Reader { grouping, layers: Vec::new(), classes: classes(root), skipped: BTreeMap::new(), points: 0 };
    let style = Style { transform, stroke: None, fill: None, stroke_width: 1.0, layer: None, hidden: false };
    reader.children(root, &style, holder, 0)?;

    for (what, n) in &reader.skipped {
        warnings.push(format!("{n} {what}"));
    }
    reader.layers.retain(|l| !l.paths.is_empty());
    if reader.layers.is_empty() {
        return Err("no shapes found in the drawing. Convert text and clones to paths first.".into());
    }
    Ok(Drawing { width, height, layers: reader.layers, warnings })
}

trait Local {
    fn has_tag_name_local(&self, name: &str) -> bool;
}

impl Local for Node<'_, '_> {
    fn has_tag_name_local(&self, name: &str) -> bool {
        self.is_element() && self.tag_name().name() == name
    }
}

/// Millimetres in one unit of an SVG length. CSS fixes the pixel at 1/96 inch.
fn unit(u: LengthUnit) -> Option<f64> {
    Some(match u {
        LengthUnit::Mm => 1.0,
        LengthUnit::Cm => 10.0,
        LengthUnit::In => 25.4,
        LengthUnit::Pt => 25.4 / 72.0,
        LengthUnit::Pc => 25.4 / 6.0,
        LengthUnit::Px | LengthUnit::None => 25.4 / 96.0,
        _ => return None,
    })
}

/// The page size, and how drawing coordinates map onto it in millimetres, Y up.
fn page(root: Node, warnings: &mut Vec<String>) -> Result<(f64, f64, Transform), String> {
    let view = root.attribute("viewBox").and_then(|v| v.parse::<ViewBox>().ok()).filter(|v| v.w > 0.0 && v.h > 0.0);
    let length = |name| {
        let l = root.attribute(name)?.parse::<Length>().ok()?;
        let mm = l.number * unit(l.unit)?;
        (mm > 0.0).then_some((mm, matches!(l.unit, LengthUnit::Px | LengthUnit::None)))
    };
    let (w, h) = (length("width"), length("height"));
    if w.is_none_or(|w| w.1) || h.is_none_or(|h| h.1) {
        warnings.push("The drawing gives no real size, so 96 units are taken as one inch. Check the dimensions.".into());
    }
    let px = 25.4 / 96.0;
    let width = w.map(|v| v.0).or(view.map(|v| v.w * px)).ok_or("the drawing has no size")?;
    let height = h.map(|v| v.0).or(view.map(|v| v.h * px)).ok_or("the drawing has no size")?;
    if width > 10_000.0 || height > 10_000.0 {
        return Err("the drawing is over 10 m across".into());
    }
    // Fitted into the page and centred, as browsers do by default.
    let (scale, x, y) = match view {
        Some(v) => {
            let k = (width / v.w).min(height / v.h);
            (k, (width - v.w * k) / 2.0 - v.x * k, (height - v.h * k) / 2.0 - v.y * k)
        }
        None => (px, 0.0, 0.0),
    };
    Ok((width, height, Transform::new(scale, 0.0, 0.0, -scale, x, height - y)))
}

/// Where the layer groups are: some programs wrap them all in one more group.
fn group_holder<'a, 'i>(mut node: Node<'a, 'i>) -> Node<'a, 'i> {
    let drawn = |n: &Node| {
        n.is_element() && !matches!(n.tag_name().name(), "defs" | "metadata" | "title" | "desc" | "style" | "namedview")
    };
    for _ in 0..4 {
        let mut content = node.children().filter(drawn);
        match (content.next(), content.next()) {
            (Some(only), None) if only.has_tag_name_local("g") && only.children().any(|c| c.has_tag_name_local("g")) => {
                node = only;
            }
            _ => break,
        }
    }
    node
}

/// Simple `.class { property: value }` rules, which Illustrator relies on.
fn classes(root: Node) -> BTreeMap<String, String> {
    let mut out: BTreeMap<String, String> = BTreeMap::new();
    for style in root.descendants().filter(|n| n.has_tag_name_local("style")) {
        for rule in style.text().unwrap_or("").split('}') {
            let Some((selectors, body)) = rule.split_once('{') else { continue };
            for name in selectors.split(',').filter_map(|s| s.trim().strip_prefix('.')) {
                let entry = out.entry(name.to_string()).or_default();
                entry.push_str(body.trim());
                entry.push(';');
            }
        }
    }
    out
}

fn hex(c: &str) -> Option<String> {
    let c = c.trim().parse::<Color>().ok()?;
    Some(format!("#{:02x}{:02x}{:02x}", c.red, c.green, c.blue))
}

impl Reader {
    /// A presentation property: the style attribute wins, then classes, then
    /// the plain attribute.
    fn property<'a>(&'a self, node: Node<'a, '_>, name: &str) -> Option<&'a str> {
        let find = |css: &'a str| {
            css.split(';').filter_map(|d| d.split_once(':')).filter(|d| d.0.trim() == name).map(|d| d.1.trim()).next_back()
        };
        node.attribute("style")
            .and_then(find)
            .or_else(|| {
                node.attribute("class")?.split_whitespace().filter_map(|c| find(self.classes.get(c)?)).next_back()
            })
            .or_else(|| node.attribute(name))
    }

    fn children(&mut self, node: Node, style: &Style, holder: Node, depth: usize) -> Result<(), String> {
        for child in node.children().filter(Node::is_element) {
            self.element(child, style, holder, depth + 1)?;
        }
        Ok(())
    }

    fn element(&mut self, node: Node, parent: &Style, holder: Node, depth: usize) -> Result<(), String> {
        if depth > MAX_DEPTH {
            return Err("the drawing is nested too deeply".into());
        }
        let tag = node.tag_name().name();
        let skipped = match tag {
            "text" => Some("piece(s) of text skipped: convert text to paths (Inkscape: Path → Object to Path)."),
            "image" => Some("picture(s) skipped: only vector shapes can be cut."),
            "use" => Some("clone(s) skipped: unlink them (Inkscape: Edit → Clone → Unlink)."),
            _ => None,
        };
        if let Some(what) = skipped {
            *self.skipped.entry(what).or_default() += 1;
            return Ok(());
        }
        if !matches!(tag, "svg" | "g" | "a" | "path" | "rect" | "circle" | "ellipse" | "line" | "polyline" | "polygon") {
            return Ok(());
        }
        if node.has_attribute("clip-path") || node.has_attribute("mask") {
            *self.skipped.entry("clip(s) or mask(s) ignored: the whole shape is cut.").or_default() += 1;
        }

        let mut style = parent.clone();
        if let Some(t) = node.attribute("transform") {
            let t: Transform = t.parse().map_err(|_| format!("cannot read the transform “{t}”"))?;
            style.transform = multiply(&parent.transform, &t);
        }
        for (name, slot) in [("stroke", &mut style.stroke), ("fill", &mut style.fill)] {
            match self.property(node, name) {
                Some("none") => *slot = None,
                Some(value) => *slot = hex(value).or(slot.take()),
                None => {}
            }
        }
        if let Some(w) = self.property(node, "stroke-width").and_then(|v| v.parse::<Length>().ok()) {
            // A unit here is a CSS one, measured against drawing units of a pixel.
            let units = unit(w.unit).map_or(w.number, |mm| w.number * mm / (25.4 / 96.0));
            if units.is_finite() && units >= 0.0 {
                style.stroke_width = units;
            }
        }
        let off = self.property(node, "display") == Some("none") || self.property(node, "visibility") == Some("hidden");

        let is_layer = match self.grouping {
            Grouping::Inkscape => node.attribute((INKSCAPE, "groupmode")) == Some("layer"),
            Grouping::Groups => tag == "g" && node.parent() == Some(holder),
            Grouping::Colour => false,
        };
        if is_layer {
            let name = node
                .attribute((INKSCAPE, "label"))
                .or_else(|| node.attribute("data-name"))
                .or_else(|| node.attribute("id"))
                .map(str::to_string)
                .unwrap_or_else(|| format!("Group {}", self.layers.len() + 1));
            style.layer = Some(name);
            style.hidden |= off;
        } else if off {
            // A hidden shape inside a visible layer is not wanted at all.
            return Ok(());
        }

        if tag == "g" || tag == "a" || tag == "svg" {
            return self.children(node, &style, holder, depth);
        }
        let mut outlines = outlines(node, &style.transform)?;
        if style.stroke.is_some() {
            let t = &style.transform;
            let width = style.stroke_width * (t.a * t.d - t.b * t.c).abs().sqrt();
            outlines.iter_mut().for_each(|p| p.width = width);
        }
        if outlines.is_empty() {
            return Ok(());
        }
        self.points += outlines.iter().map(|p| p.points.len()).sum::<usize>();
        if self.points > MAX_POINTS {
            return Err("the drawing is too detailed; simplify its paths".into());
        }
        let color = style.stroke.clone().or_else(|| style.fill.clone());
        let name = match (&style.layer, self.grouping) {
            (Some(n), _) => n.clone(),
            (None, Grouping::Colour) => format!("Colour {}", color.as_deref().unwrap_or("#000000")),
            (None, _) => "Not in a layer".into(),
        };
        let layer = match self.layers.iter().position(|l| l.name == name) {
            Some(i) => &mut self.layers[i],
            None => {
                if self.layers.len() >= MAX_LAYERS {
                    return Err("the drawing has too many layers".into());
                }
                self.layers.push(Layer { name, color: None, hidden: style.hidden, paths: Vec::new() });
                self.layers.last_mut().expect("just pushed")
            }
        };
        layer.color = layer.color.take().or(color);
        layer.paths.extend(outlines);
        Ok(())
    }
}

/// `a` applied after `b`.
fn multiply(a: &Transform, b: &Transform) -> Transform {
    Transform::new(
        a.a * b.a + a.c * b.b,
        a.b * b.a + a.d * b.b,
        a.a * b.c + a.c * b.d,
        a.b * b.c + a.d * b.d,
        a.a * b.e + a.c * b.f + a.e,
        a.b * b.e + a.d * b.f + a.f,
    )
}

/// Collects outlines, mapping drawing coordinates to millimetres as it goes so
/// that curves are flattened to the same accuracy whatever their scale.
struct Pen<'a> {
    t: &'a Transform,
    out: Vec<Path>,
    now: Vec<Pt>,
}

impl Pen<'_> {
    fn map(&self, x: f64, y: f64) -> Pt {
        let t = self.t;
        [t.a * x + t.c * y + t.e, t.b * x + t.d * y + t.f]
    }

    fn move_to(&mut self, x: f64, y: f64) {
        self.end(false);
        let p = self.map(x, y);
        self.now.push(p);
    }

    fn line_to(&mut self, x: f64, y: f64) {
        let p = self.map(x, y);
        self.now.push(p);
    }

    fn curve_to(&mut self, c1: (f64, f64), c2: (f64, f64), to: (f64, f64)) {
        let Some(&from) = self.now.last() else { return };
        let (a, b, c) = (self.map(c1.0, c1.1), self.map(c2.0, c2.1), self.map(to.0, to.1));
        flatten(&mut self.now, [from, a, b, c], 0);
    }

    /// Finish the current outline.
    fn end(&mut self, close: bool) {
        let mut points = std::mem::take(&mut self.now);
        points.dedup_by(|a, b| dist(*a, *b) < 1e-6);
        let mut closed = close;
        if points.len() > 2 && dist(points[0], points[points.len() - 1]) < 1e-3 {
            points.pop();
            closed = true;
        }
        if points.len() > 1 && points.iter().all(|p| p[0].is_finite() && p[1].is_finite()) {
            let closed = closed && points.len() > 2;
            self.out.push(Path { points, closed, width: 0.0 });
        }
    }
}

fn flatten(out: &mut Vec<Pt>, c: [Pt; 4], depth: u32) {
    // How far the control points are from where a straight line would put them.
    let off = |i: usize, t: f64| dist(c[i], [c[0][0] + (c[3][0] - c[0][0]) * t, c[0][1] + (c[3][1] - c[0][1]) * t]);
    if depth >= 16 || off(1, 1.0 / 3.0).max(off(2, 2.0 / 3.0)) <= TOLERANCE || out.len() > MAX_POINTS {
        out.push(c[3]);
        return;
    }
    let mid = |a: Pt, b: Pt| [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0];
    let (ab, bc, cd) = (mid(c[0], c[1]), mid(c[1], c[2]), mid(c[2], c[3]));
    let (abc, bcd) = (mid(ab, bc), mid(bc, cd));
    let m = mid(abc, bcd);
    flatten(out, [c[0], ab, abc, m], depth + 1);
    flatten(out, [m, bcd, cd, c[3]], depth + 1);
}

/// The outlines an element draws.
fn outlines(node: Node, t: &Transform) -> Result<Vec<Path>, String> {
    let num = |name: &str| node.attribute(name).and_then(|v| v.parse::<Length>().ok()).map(|l| l.number);
    let mut pen = Pen { t, out: Vec::new(), now: Vec::new() };
    match node.tag_name().name() {
        "path" => {
            let mut at = (0.0, 0.0);
            let mut start = (0.0, 0.0);
            for segment in SimplifyingPathParser::from(node.attribute("d").unwrap_or("")) {
                // As browsers do: draw up to the first mistake.
                let Ok(segment) = segment else { break };
                // A path may carry on after closing without a new move.
                if pen.now.is_empty() && !matches!(segment, SimplePathSegment::MoveTo { .. } | SimplePathSegment::ClosePath) {
                    pen.move_to(at.0, at.1);
                }
                match segment {
                    SimplePathSegment::MoveTo { x, y } => {
                        pen.move_to(x, y);
                        (at, start) = ((x, y), (x, y));
                    }
                    SimplePathSegment::LineTo { x, y } => {
                        pen.line_to(x, y);
                        at = (x, y);
                    }
                    SimplePathSegment::CurveTo { x1, y1, x2, y2, x, y } => {
                        pen.curve_to((x1, y1), (x2, y2), (x, y));
                        at = (x, y);
                    }
                    SimplePathSegment::Quadratic { x1, y1, x, y } => {
                        let lift = |a: f64, q: f64| a + (q - a) * 2.0 / 3.0;
                        pen.curve_to((lift(at.0, x1), lift(at.1, y1)), (lift(x, x1), lift(y, y1)), (x, y));
                        at = (x, y);
                    }
                    SimplePathSegment::ClosePath => {
                        pen.end(true);
                        at = start;
                    }
                }
            }
        }
        "line" => {
            pen.move_to(num("x1").unwrap_or(0.0), num("y1").unwrap_or(0.0));
            pen.line_to(num("x2").unwrap_or(0.0), num("y2").unwrap_or(0.0));
        }
        tag @ ("polyline" | "polygon") => {
            for (i, (x, y)) in PointsParser::from(node.attribute("points").unwrap_or("")).enumerate() {
                if i == 0 { pen.move_to(x, y) } else { pen.line_to(x, y) }
            }
            pen.end(tag == "polygon");
        }
        "rect" => {
            let (x, y) = (num("x").unwrap_or(0.0), num("y").unwrap_or(0.0));
            let (w, h) = (num("width").unwrap_or(0.0), num("height").unwrap_or(0.0));
            if w > 0.0 && h > 0.0 {
                let rx = num("rx").or(num("ry")).unwrap_or(0.0).clamp(0.0, w / 2.0);
                let ry = num("ry").or(num("rx")).unwrap_or(0.0).clamp(0.0, h / 2.0);
                // Each corner is a quarter ellipse, drawn as one Bézier.
                const K: f64 = 0.552_284_75;
                pen.move_to(x + rx, y);
                pen.line_to(x + w - rx, y);
                pen.curve_to((x + w - rx + rx * K, y), (x + w, y + ry - ry * K), (x + w, y + ry));
                pen.line_to(x + w, y + h - ry);
                pen.curve_to((x + w, y + h - ry + ry * K), (x + w - rx + rx * K, y + h), (x + w - rx, y + h));
                pen.line_to(x + rx, y + h);
                pen.curve_to((x + rx - rx * K, y + h), (x, y + h - ry + ry * K), (x, y + h - ry));
                pen.line_to(x, y + ry);
                pen.curve_to((x, y + ry - ry * K), (x + rx - rx * K, y), (x + rx, y));
                pen.end(true);
            }
        }
        tag @ ("circle" | "ellipse") => {
            let (cx, cy) = (num("cx").unwrap_or(0.0), num("cy").unwrap_or(0.0));
            let (rx, ry) = if tag == "circle" {
                let r = num("r").unwrap_or(0.0);
                (r, r)
            } else {
                (num("rx").unwrap_or(0.0), num("ry").unwrap_or(0.0))
            };
            if rx > 0.0 && ry > 0.0 {
                const K: f64 = 0.552_284_75;
                let (kx, ky) = (rx * K, ry * K);
                pen.move_to(cx + rx, cy);
                pen.curve_to((cx + rx, cy + ky), (cx + kx, cy + ry), (cx, cy + ry));
                pen.curve_to((cx - kx, cy + ry), (cx - rx, cy + ky), (cx - rx, cy));
                pen.curve_to((cx - rx, cy - ky), (cx - kx, cy - ry), (cx, cy - ry));
                pen.curve_to((cx + kx, cy - ry), (cx + rx, cy - ky), (cx + rx, cy));
                pen.end(true);
            }
        }
        _ => {}
    }
    pen.end(false);
    Ok(pen.out)
}

/// The centre and radius of an outline that is a circle, however it was drawn.
pub fn as_circle(path: &Path) -> Option<(Pt, f64)> {
    if !path.closed || path.points.len() < 8 {
        return None;
    }
    let p = &path.points;
    let bounds = crate::geom::Bounds::of(p.iter().copied());
    let centre = [(bounds.min[0] + bounds.max[0]) / 2.0, (bounds.min[1] + bounds.max[1]) / 2.0];
    let r = (bounds.width() + bounds.height()) / 4.0;
    let slack = 0.02 + r * 0.01;
    // The middles of the sides too, so that a polygon does not pass.
    let round = (0..p.len()).all(|i| {
        let (a, b) = (p[i], p[(i + 1) % p.len()]);
        let middle = [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0];
        (dist(a, centre) - r).abs() <= slack && (dist(middle, centre) - r).abs() <= slack + 0.03
    });
    round.then_some((centre, r))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::Bounds;

    fn bounds(p: &Path) -> Bounds {
        Bounds::of(p.points.iter().copied())
    }

    fn near(a: f64, b: f64) -> bool {
        (a - b).abs() < 0.03
    }

    #[test]
    fn reads_layers_units_and_transforms() {
        let d = parse(
            r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:inkscape="http://www.inkscape.org/namespaces/inkscape"
                 width="100mm" height="50mm" viewBox="0 0 200 100">
              <g inkscape:groupmode="layer" inkscape:label="Outline" transform="translate(20,10)">
                <rect x="0" y="0" width="40" height="20" style="stroke:#ff0000;fill:none"/>
              </g>
              <g inkscape:groupmode="layer" inkscape:label="Holes" style="display:none">
                <circle cx="100" cy="50" r="10"/>
              </g>
              <text>hi</text>
            </svg>"##,
        )
        .unwrap();
        assert_eq!((d.width, d.height), (100.0, 50.0));
        assert_eq!(d.layers.iter().map(|l| l.name.as_str()).collect::<Vec<_>>(), ["Outline", "Holes"]);
        assert_eq!((d.layers[0].color.as_deref(), d.layers[0].hidden, d.layers[1].hidden), (Some("#ff0000"), false, true));
        // Two units to the millimetre, and Y runs upwards from the bottom.
        let b = bounds(&d.layers[0].paths[0]);
        assert!(near(b.min[0], 10.0) && near(b.max[0], 30.0) && near(b.min[1], 35.0) && near(b.max[1], 45.0), "{b:?}");
        let (c, r) = as_circle(&d.layers[1].paths[0]).unwrap();
        assert!(near(c[0], 50.0) && near(c[1], 25.0) && near(r, 5.0));
        assert!(as_circle(&d.layers[0].paths[0]).is_none());
        assert!(d.warnings.iter().any(|w| w.contains("text")));
    }

    #[test]
    fn groups_by_group_then_by_colour() {
        let groups = parse(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="10mm" height="10mm">
              <g id="Layer_1"><g id="cut"><path d="M0 0h5v5z"/></g><g id="mark"><path d="M1 1 q 2 2 4 0"/></g></g>
            </svg>"#,
        )
        .unwrap();
        assert_eq!(groups.layers.iter().map(|l| l.name.as_str()).collect::<Vec<_>>(), ["cut", "mark"]);
        assert!(groups.layers[0].paths[0].closed && !groups.layers[1].paths[0].closed);

        let colours = parse(
            r#"<!DOCTYPE svg PUBLIC "-//W3C//DTD SVG 1.1//EN" "http://www.w3.org/Graphics/SVG/1.1/DTD/svg11.dtd">
            <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 96 96">
              <style>.a{stroke:#00f}</style>
              <line class="a" x1="0" y1="0" x2="96" y2="0"/><polygon stroke="red" points="0,0 10,0 10,10"/>
            </svg>"#,
        )
        .unwrap();
        assert_eq!(colours.layers.iter().map(|l| l.name.as_str()).collect::<Vec<_>>(), ["Colour #0000ff", "Colour #ff0000"]);
        // No units: 96 to the inch, with a warning.
        assert!(near(colours.width, 25.4) && !colours.warnings.is_empty());
    }

    #[test]
    fn arcs_and_nonsense() {
        let d = parse(r#"<svg xmlns="http://www.w3.org/2000/svg" width="20mm" height="20mm" viewBox="0 0 20 20">
              <path d="M5 10 A5 5 0 1 0 15 10 A5 5 0 1 0 5 10 Z"/></svg>"#)
        .unwrap();
        let (c, r) = as_circle(&d.layers[0].paths[0]).unwrap();
        assert!(near(c[0], 10.0) && near(c[1], 10.0) && near(r, 5.0));
        assert!(parse("<html/>").is_err());
        assert!(parse("not xml").is_err());
        assert!(parse(r#"<svg xmlns="http://www.w3.org/2000/svg" width="9mm" height="9mm"/>"#).is_err());
    }
}
