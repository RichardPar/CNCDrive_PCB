//! 2D geometry helpers. All units are millimetres.
//!
//! Solid contours are counter-clockwise and holes clockwise, so that any
//! collection of them can be unioned with the non-zero fill rule.

use i_overlay::core::fill_rule::FillRule;
use i_overlay::core::overlay_rule::OverlayRule;
use i_overlay::float::simplify::SimplifyShape;
use i_overlay::float::single::SingleFloatOverlay;
use std::f64::consts::{PI, TAU};

pub type Pt = [f64; 2];
pub type Contour = Vec<Pt>;
pub type Shape = Vec<Contour>;
pub type Shapes = Vec<Shape>;

/// Maximum distance between a true arc and its polygon approximation.
pub const CHORD_TOL: f64 = 0.004;

pub fn dist(a: Pt, b: Pt) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

/// Number of segments needed to draw `sweep` radians of radius `r`.
pub fn arc_segments(r: f64, sweep: f64) -> usize {
    if r <= CHORD_TOL {
        return 4;
    }
    let step = 2.0 * (1.0 - CHORD_TOL / r).acos();
    let n = (sweep.abs() / step).ceil() as usize;
    n.clamp(2, 720).max((sweep.abs() / (PI / 6.0)).ceil() as usize)
}

pub fn circle(c: Pt, r: f64) -> Contour {
    let n = arc_segments(r, TAU).max(12);
    (0..n)
        .map(|i| {
            let a = TAU * i as f64 / n as f64;
            [c[0] + r * a.cos(), c[1] + r * a.sin()]
        })
        .collect()
}

pub fn signed_area(c: &[Pt]) -> f64 {
    let n = c.len();
    (0..n)
        .map(|i| {
            let (a, b) = (c[i], c[(i + 1) % n]);
            a[0] * b[1] - b[0] * a[1]
        })
        .sum::<f64>()
        / 2.0
}

pub fn make_ccw(mut c: Contour) -> Contour {
    if signed_area(&c) < 0.0 {
        c.reverse();
    }
    c
}

pub fn convex_hull(mut pts: Vec<Pt>) -> Contour {
    pts.sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])));
    pts.dedup();
    if pts.len() < 3 {
        return pts;
    }
    let cross = |o: Pt, a: Pt, b: Pt| (a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0]);
    let mut hull: Vec<Pt> = Vec::with_capacity(pts.len() * 2);
    for pass in 0..2 {
        let start = hull.len();
        let iter: Box<dyn Iterator<Item = &Pt>> = if pass == 0 {
            Box::new(pts.iter())
        } else {
            Box::new(pts.iter().rev())
        };
        for &p in iter {
            while hull.len() >= start + 2 && cross(hull[hull.len() - 2], hull[hull.len() - 1], p) <= 0.0 {
                hull.pop();
            }
            hull.push(p);
        }
        hull.pop();
    }
    hull
}

#[derive(Debug, Clone, Copy, serde::Serialize)]
pub struct Bounds {
    pub min: Pt,
    pub max: Pt,
}

impl Bounds {
    pub fn empty() -> Self {
        Bounds { min: [f64::MAX; 2], max: [f64::MIN; 2] }
    }
    pub fn is_empty(&self) -> bool {
        self.min[0] > self.max[0]
    }
    pub fn add(&mut self, p: Pt) {
        for i in 0..2 {
            self.min[i] = self.min[i].min(p[i]);
            self.max[i] = self.max[i].max(p[i]);
        }
    }
    pub fn of(points: impl IntoIterator<Item = Pt>) -> Self {
        let mut b = Bounds::empty();
        points.into_iter().for_each(|p| b.add(p));
        b
    }
    pub fn width(&self) -> f64 {
        if self.is_empty() { 0.0 } else { self.max[0] - self.min[0] }
    }
    pub fn height(&self) -> f64 {
        if self.is_empty() { 0.0 } else { self.max[1] - self.min[1] }
    }
    pub fn overlaps(&self, o: &Bounds, slack: f64) -> bool {
        (0..2).all(|i| self.min[i] <= o.max[i] + slack && o.min[i] <= self.max[i] + slack)
    }
}

pub fn shapes_points(s: &Shapes) -> impl Iterator<Item = Pt> + '_ {
    s.iter().flatten().flatten().copied()
}

/// Union of contours (non-zero fill).
pub fn union(contours: &[Contour]) -> Shapes {
    if contours.is_empty() {
        return Vec::new();
    }
    contours.to_vec().simplify_shape(FillRule::NonZero)
}

/// Shapes from nested outlines: one inside another is a hole in it, one inside
/// that is solid again, whichever way round each was drawn.
pub fn even_odd(contours: &[Contour]) -> Shapes {
    if contours.is_empty() {
        return Vec::new();
    }
    contours.to_vec().simplify_shape(FillRule::EvenOdd)
}

fn flatten(s: &Shapes) -> Vec<Contour> {
    s.iter().flatten().cloned().collect()
}

pub fn difference(a: &Shapes, b: &[Contour]) -> Shapes {
    if a.is_empty() || b.is_empty() {
        return a.clone();
    }
    flatten(a).overlay(&b.to_vec(), OverlayRule::Difference, FillRule::NonZero)
}

pub fn intersection(a: &Shapes, b: &Shapes) -> Shapes {
    if a.is_empty() || b.is_empty() {
        return Vec::new();
    }
    flatten(a).overlay(&flatten(b), OverlayRule::Intersect, FillRule::NonZero)
}

/// Grow (`d > 0`) or shrink (`d < 0`) shapes, with rounded corners.
///
/// Built as the shapes plus (or minus) a disc swept along every edge, using
/// only boolean operations. Arcs are circumscribed, so a grown outline is never
/// closer than `d` to the original. (Offsetting each contour directly can fold
/// back on itself in shapes with many small holes, putting a tool path on the
/// copper.)
pub fn offset(shapes: &Shapes, d: f64) -> Shapes {
    if shapes.is_empty() || d == 0.0 {
        return shapes.clone();
    }
    // Thin near-collinear vertices first, and make up the difference in radius.
    const THIN: f64 = 0.002;
    let thinned = simplify(shapes, THIN);
    let r = d.abs() + THIN;
    let half = (arc_segments(r, TAU).max(12)).div_ceil(2);
    let outer = r / (PI / (2.0 * half as f64)).cos();
    let mut sweeps: Vec<Contour> = Vec::new();
    for c in thinned.iter().flatten() {
        for i in 0..c.len() {
            let (a, b) = (c[i], c[(i + 1) % c.len()]);
            let heading = (b[1] - a[1]).atan2(b[0] - a[0]);
            let cap = |centre: Pt, from: f64| {
                (0..=half).map(move |k| {
                    let t = from + PI * k as f64 / half as f64;
                    [centre[0] + outer * t.cos(), centre[1] + outer * t.sin()]
                })
            };
            sweeps.push(cap(b, heading - PI / 2.0).chain(cap(a, heading + PI / 2.0)).collect());
        }
    }
    if d > 0.0 {
        sweeps.extend(thinned.into_iter().flatten());
        union(&sweeps)
    } else {
        difference(&thinned, &union(&sweeps).into_iter().flatten().collect::<Vec<_>>())
    }
}

/// Drop vertices that lie within `tol` of the simplified outline (Douglas-Peucker).
pub fn simplify(shapes: &Shapes, tol: f64) -> Shapes {
    let off_line = |p: Pt, a: Pt, b: Pt| {
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let l = dx * dx + dy * dy;
        let t = if l > 0.0 { (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / l).clamp(0.0, 1.0) } else { 0.0 };
        dist(p, [a[0] + t * dx, a[1] + t * dy])
    };
    let thin = |c: &Contour| -> Contour {
        if c.len() < 8 {
            return c.clone();
        }
        // Split the closed ring at the vertex farthest from the first one.
        let far = (1..c.len()).max_by(|&a, &b| dist(c[0], c[a]).total_cmp(&dist(c[0], c[b]))).unwrap();
        let ring: Vec<Pt> = c.iter().chain(c.first()).copied().collect();
        let mut keep = vec![false; ring.len()];
        keep[0] = true;
        keep[far] = true;
        let mut spans = vec![(0, far), (far, ring.len() - 1)];
        while let Some((a, b)) = spans.pop() {
            let worst = (a + 1..b)
                .map(|i| (i, off_line(ring[i], ring[a], ring[b])))
                .max_by(|x, y| x.1.total_cmp(&y.1));
            if let Some((i, _)) = worst.filter(|w| w.1 > tol) {
                keep[i] = true;
                spans.extend([(a, i), (i, b)]);
            }
        }
        (0..c.len()).filter(|&i| keep[i]).map(|i| c[i]).collect()
    };
    shapes
        .iter()
        .map(|s| s.iter().map(thin).filter(|c| c.len() >= 3).collect::<Shape>())
        .filter(|s| !s.is_empty())
        .collect()
}

pub fn total_area(s: &Shapes) -> f64 {
    s.iter().flatten().map(|c| signed_area(c)).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square(x: f64, y: f64, s: f64) -> Contour {
        vec![[x, y], [x + s, y], [x + s, y + s], [x, y + s]]
    }

    #[test]
    fn offset_grows_and_shrinks() {
        let s = union(&[square(0.0, 0.0, 10.0)]);
        let grown = total_area(&offset(&s, 1.0));
        // Grown outlines may sit up to 6 µm further out, never further in.
        let exact = 100.0 + 40.0 + PI;
        assert!(grown > exact - 0.02 && grown < exact + 0.35, "{grown}");
        let shrunk = total_area(&offset(&s, -1.0));
        assert!(shrunk > 63.7 && shrunk < 64.02, "{shrunk}");
    }

    #[test]
    fn offset_merges_close_islands_and_keeps_holes() {
        let s = union(&[square(0.0, 0.0, 1.0), square(1.2, 0.0, 1.0)]);
        assert_eq!(s.len(), 2);
        assert_eq!(offset(&s, 0.2).len(), 1);
        let mut hole = square(1.0, 1.0, 8.0);
        hole.reverse();
        let ring = union(&[square(0.0, 0.0, 10.0), hole]);
        let g = offset(&ring, 0.5);
        let exact = 11.0f64.powi(2) - (1.0 - PI / 4.0) - 49.0;
        let area = total_area(&g);
        assert!(area > exact - 0.05 && area < exact + 0.45, "{area}");
    }

    #[test]
    fn offset_of_a_perforated_plane_never_touches_it() {
        // A ground pour with many holes, some narrower than the offset.
        let mut parts = vec![square(0.0, 0.0, 20.0)];
        for i in 0..8 {
            for j in 0..8 {
                let mut h = circle([2.0 + 2.3 * i as f64, 2.0 + 2.3 * j as f64], 0.1 + 0.12 * ((i + j) % 8) as f64);
                h.reverse();
                parts.push(h);
            }
        }
        let plane = union(&parts);
        let edges: Vec<(Pt, Pt)> = plane
            .iter()
            .flatten()
            .flat_map(|c| (0..c.len()).map(move |i| (c[i], c[(i + 1) % c.len()])))
            .collect();
        for d in [0.07, 0.4, 0.6] {
            for c in offset(&plane, d).iter().flatten() {
                for i in 0..c.len() {
                    let (p, q) = (c[i], c[(i + 1) % c.len()]);
                    for p in [p, [(p[0] + q[0]) / 2.0, (p[1] + q[1]) / 2.0]] {
                        let near = edges
                            .iter()
                            .map(|&(a, b)| {
                                let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
                                let t = (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / (dx * dx + dy * dy).max(1e-12))
                                    .clamp(0.0, 1.0);
                                dist(p, [a[0] + t * dx, a[1] + t * dy])
                            })
                            .fold(f64::MAX, f64::min);
                        assert!(near > d - 0.003, "offset {d}: {near} at {p:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn hull_of_square_with_interior_point() {
        let mut p = square(0.0, 0.0, 2.0);
        p.push([1.0, 1.0]);
        let h = convex_hull(p);
        assert_eq!(h.len(), 4);
        assert!(signed_area(&h) > 0.0);
    }
}
